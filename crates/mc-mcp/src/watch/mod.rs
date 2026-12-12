use crate::config::WatchProjectConfig;
use anyhow::{Context, Result, anyhow, bail};
use mc_mcp_core::model::{WorkspaceFileUpsert, WorkspaceSyncPayload, sha256_hex};
use notify::RecursiveMode;
use notify_debouncer_mini::{DebouncedEventKind, new_debouncer};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct WatchOptions {
    pub server: Option<String>,
    pub token: String,
    pub profile: Option<String>,
    pub dir: PathBuf,
    pub once: bool,
}

#[derive(Debug, Deserialize)]
struct RemoteManifestResponse {
    files: HashMap<String, String>,
}

pub async fn run_watch(opts: WatchOptions) -> Result<()> {
    let root = std::fs::canonicalize(&opts.dir)
        .with_context(|| format!("workspace directory not found: {}", opts.dir.display()))?;
    let proj_cfg = WatchProjectConfig::load_or_detect(&root);

    let server = opts
        .server
        .or(proj_cfg.server)
        .ok_or_else(|| anyhow!("--server (or `server` in mc-mcp.toml / MC_MCP_SERVER) is required"))?
        .trim_end_matches('/')
        .to_string();

    let profile = opts
        .profile
        .or(proj_cfg.profile)
        .ok_or_else(|| anyhow!("--profile (or `profile` in mc-mcp.toml / MC_MCP_PROFILE) is required"))?;

    let modules = if proj_cfg.modules.is_empty() {
        vec!["common".to_string()]
    } else {
        proj_cfg.modules
    };

    tracing::info!(
        server = %server,
        profile = %profile,
        dir = %root.display(),
        modules = ?modules,
        "starting mc-mcp workspace watcher"
    );

    let http = reqwest::Client::builder()
        .user_agent(format!("mc-mcp-watch/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;

    // 1. Fetch remote manifest of relative_path -> sha256
    let remote_manifest = fetch_remote_manifest(&http, &server, &opts.token, &profile).await?;
    let mut synced_hashes = remote_manifest.clone();

    // 2. Scan local files across all configured modules
    let local_files = scan_workspace_files(&root, &modules);

    // Group initial diff by module
    let mut upserts_by_mod: BTreeMap<String, Vec<WorkspaceFileUpsert>> = BTreeMap::new();
    let mut deletes_by_mod: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for (rel_path, (module, content, sha)) in &local_files {
        if remote_manifest.get(rel_path) != Some(sha) {
            upserts_by_mod
                .entry(module.clone())
                .or_default()
                .push(WorkspaceFileUpsert {
                    path: rel_path.clone(),
                    sha256: sha.clone(),
                    content: content.clone(),
                });
        }
    }

    for remote_path in remote_manifest.keys() {
        if !local_files.contains_key(remote_path) {
            let module = module_for_rel_path(remote_path, &modules);
            deletes_by_mod
                .entry(module)
                .or_default()
                .push(remote_path.clone());
        }
    }

    let mut all_modules: HashSet<String> = HashSet::new();
    all_modules.extend(upserts_by_mod.keys().cloned());
    all_modules.extend(deletes_by_mod.keys().cloned());

    if all_modules.is_empty() {
        tracing::info!(
            tracked_files = local_files.len(),
            "workspace already in sync with remote server"
        );
    } else {
        for module in all_modules {
            let upserts = upserts_by_mod.remove(&module).unwrap_or_default();
            let deletes = deletes_by_mod.remove(&module).unwrap_or_default();
            let t0 = Instant::now();
            push_sync_batch(&http, &server, &opts.token, &profile, &module, &upserts, &deletes)
                .await?;
            for u in &upserts {
                synced_hashes.insert(u.path.clone(), u.sha256.clone());
            }
            for d in &deletes {
                synced_hashes.remove(d);
            }
            tracing::info!(
                module = %module,
                upserts = upserts.len(),
                deletes = deletes.len(),
                elapsed_ms = t0.elapsed().as_millis(),
                "initial workspace sync pushed"
            );
        }
    }

    if opts.once {
        return Ok(());
    }

    // 3. Watch filesystem with 300ms debounce
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<PathBuf>>();
    let mut debouncer = new_debouncer(
        Duration::from_millis(300),
        move |res: notify_debouncer_mini::DebounceEventResult| {
            match res {
                Ok(events) => {
                    let paths: Vec<PathBuf> = events
                        .into_iter()
                        .filter(|e| matches!(e.kind, DebouncedEventKind::Any | DebouncedEventKind::AnyContinuous))
                        .map(|e| e.path)
                        .collect();
                    if !paths.is_empty() {
                        let _ = tx.send(paths);
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "file watcher error");
                }
            }
        },
    )
    .context("failed to initialize filesystem watcher")?;

    let mut watched_any = false;
    for module in &modules {
        let mod_dir = root.join(module);
        let watch_target = if mod_dir.is_dir() {
            mod_dir
        } else {
            root.clone()
        };
        debouncer
            .watcher()
            .watch(&watch_target, RecursiveMode::Recursive)
            .with_context(|| format!("failed to watch {}", watch_target.display()))?;
        watched_any = true;
    }
    if !watched_any {
        debouncer
            .watcher()
            .watch(&root, RecursiveMode::Recursive)?;
    }

    tracing::info!("watching for local changes (Ctrl+C to stop)...");

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("received Ctrl+C, stopping workspace watcher");
                break;
            }
            maybe_paths = rx.recv() => {
                let Some(paths) = maybe_paths else {
                    break;
                };
                if let Err(err) = handle_fs_batch(
                    &http,
                    &server,
                    &opts.token,
                    &profile,
                    &root,
                    &modules,
                    &mut synced_hashes,
                    paths,
                ).await {
                    tracing::error!(error = %err, "failed to push incremental workspace sync");
                }
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn handle_fs_batch(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    profile: &str,
    root: &Path,
    modules: &[String],
    synced_hashes: &mut HashMap<String, String>,
    paths: Vec<PathBuf>,
) -> Result<()> {
    let mut unique_rel: HashSet<String> = HashSet::new();
    for p in paths {
        let Ok(rel) = p.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_tracked_relative_path(&rel_str) {
            unique_rel.insert(rel_str);
        }
    }

    if unique_rel.is_empty() {
        return Ok(());
    }

    let mut upserts_by_mod: BTreeMap<String, Vec<WorkspaceFileUpsert>> = BTreeMap::new();
    let mut deletes_by_mod: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for rel_str in unique_rel {
        let full = root.join(&rel_str);
        let module = module_for_rel_path(&rel_str, modules);
        if full.is_file() {
            let Ok(content) = std::fs::read_to_string(&full) else {
                continue;
            };
            let sha = sha256_hex(content.as_bytes());
            if synced_hashes.get(&rel_str) != Some(&sha) {
                upserts_by_mod
                    .entry(module)
                    .or_default()
                    .push(WorkspaceFileUpsert {
                        path: rel_str,
                        sha256: sha,
                        content,
                    });
            }
        } else if synced_hashes.contains_key(&rel_str) {
            deletes_by_mod.entry(module).or_default().push(rel_str);
        }
    }

    let mut mods: HashSet<String> = HashSet::new();
    mods.extend(upserts_by_mod.keys().cloned());
    mods.extend(deletes_by_mod.keys().cloned());

    for module in mods {
        let upserts = upserts_by_mod.remove(&module).unwrap_or_default();
        let deletes = deletes_by_mod.remove(&module).unwrap_or_default();
        if upserts.is_empty() && deletes.is_empty() {
            continue;
        }
        let t0 = Instant::now();
        push_sync_batch(http, server, token, profile, &module, &upserts, &deletes).await?;
        for u in &upserts {
            synced_hashes.insert(u.path.clone(), u.sha256.clone());
        }
        for d in &deletes {
            synced_hashes.remove(d);
        }
        tracing::info!(
            module = %module,
            upserts = upserts.len(),
            deletes = deletes.len(),
            elapsed_ms = t0.elapsed().as_millis(),
            "synced workspace delta"
        );
    }

    Ok(())
}

async fn fetch_remote_manifest(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    profile: &str,
) -> Result<HashMap<String, String>> {
    let url = format!("{server}/api/workspaces/{}/manifest", urlencoding::encode(profile));
    let resp = http
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .with_context(|| format!("failed to fetch workspace manifest from {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("GET {url} returned HTTP {status}: {body}");
    }
    let parsed: RemoteManifestResponse = resp.json().await?;
    Ok(parsed.files)
}

async fn push_sync_batch(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    profile: &str,
    module: &str,
    upserts: &[WorkspaceFileUpsert],
    deletes: &[String],
) -> Result<()> {
    let url = format!("{server}/api/workspaces/{}/sync", urlencoding::encode(profile));
    let payload = WorkspaceSyncPayload {
        module: module.to_string(),
        upserts: upserts.to_vec(),
        deletes: deletes.to_vec(),
    };
    let resp = http
        .post(&url)
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("failed to push workspace sync to {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("POST {url} returned HTTP {status}: {body}");
    }
    Ok(())
}

/// Scan all tracked files under `<module>/src/main` and `<module>/src/generated` (or `src/main` / `src/generated`).
fn scan_workspace_files(
    root: &Path,
    modules: &[String],
) -> HashMap<String, (String, String, String)> {
    let mut map = HashMap::new();

    for module in modules {
        let mod_root = if root.join(module).is_dir() {
            root.join(module)
        } else {
            root.to_path_buf()
        };
        for src_sub in ["src/main", "src/generated"] {
            let dir = mod_root.join(src_sub);
            if !dir.is_dir() {
                continue;
            }
            for entry in WalkDir::new(&dir).into_iter().filter_map(Result::ok) {
                if !entry.file_type().is_file() {
                    continue;
                }
                let Ok(rel) = entry.path().strip_prefix(root) else {
                    continue;
                };
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                if !is_tracked_relative_path(&rel_str) {
                    continue;
                }
                if let Ok(content) = std::fs::read_to_string(entry.path()) {
                    let sha = sha256_hex(content.as_bytes());
                    map.insert(rel_str, (module.clone(), content, sha));
                }
            }
        }
    }

    map
}

pub fn is_tracked_relative_path(rel_path: &str) -> bool {
    let norm = rel_path.replace('\\', "/");
    if !(norm.contains("src/main/") || norm.contains("src/generated/")) {
        return false;
    }
    if norm.contains("META-INF/services/") && !norm.ends_with('/') {
        return true;
    }
    norm.ends_with(".java")
        || norm.ends_with(".json")
        || norm.ends_with(".toml")
        || norm.ends_with(".accesswidener")
        || norm.ends_with(".cfg")
}

fn module_for_rel_path(rel_path: &str, modules: &[String]) -> String {
    let first = rel_path.split('/').next().unwrap_or("");
    if modules.iter().any(|m| m == first) {
        first.to_string()
    } else {
        modules
            .first()
            .cloned()
            .unwrap_or_else(|| "common".to_string())
    }
}
