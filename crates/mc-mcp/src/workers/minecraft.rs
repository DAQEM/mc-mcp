use crate::db::{jobs, sources};
use crate::workers::{JobCancelToken, WorkerPool};
use anyhow::{Context, Result, anyhow, bail};
use mc_mcp_core::{
    bytecode::parse_class_bytes_to_symbols,
    java_ast::parse_java_source,
    model::{ExtractedResource, ExtractedSymbol, SourceRecord},
    resources::extract_resource_from_file,
};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;
use uuid::Uuid;

pub const MOJANG_MANIFEST_URL: &str =
    "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub const VINEFLOWER_VERSION: &str = "1.12.0";
pub const VINEFLOWER_URL: &str =
    "https://github.com/Vineflower/vineflower/releases/download/1.12.0/vineflower-1.12.0.jar";
pub const VINEFLOWER_SHA256: &str =
    "1dfcfe974395734fa467ce620661c7623d05ba83670de0529b1fbd63ff548b9d";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MojangManifest {
    pub latest: MojangLatest,
    pub versions: Vec<MojangVersionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MojangLatest {
    pub release: String,
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MojangVersionEntry {
    pub id: String,
    #[serde(rename = "type")]
    pub version_type: String,
    pub url: String,
    #[serde(rename = "releaseTime")]
    pub release_time: String,
    pub sha1: Option<String>,
}

#[derive(Debug, Deserialize)]
struct VersionMetaJson {
    downloads: VersionDownloads,
}

#[derive(Debug, Deserialize)]
struct VersionDownloads {
    client: DownloadArtifact,
}

#[derive(Debug, Deserialize)]
struct DownloadArtifact {
    sha1: String,
    url: String,
}

/// Fetch Mojang version manifest v2 (with a simple on-disk cache fallback).
pub async fn fetch_mojang_manifest(
    http: &reqwest::Client,
    data_dir: &Path,
) -> Result<MojangManifest> {
    let cache_path = data_dir.join("cache").join("minecraft").join("version_manifest_v2.json");
    match http.get(MOJANG_MANIFEST_URL).send().await {
        Ok(resp) if resp.status().is_success() => {
            let text = resp.text().await?;
            let manifest: MojangManifest =
                serde_json::from_str(&text).context("failed to parse Mojang manifest v2")?;
            if let Some(parent) = cache_path.parent() {
                let _ = tokio::fs::create_dir_all(parent).await;
                let _ = tokio::fs::write(&cache_path, &text).await;
            }
            Ok(manifest)
        }
        other => {
            if cache_path.is_file() {
                let cached = tokio::fs::read_to_string(&cache_path).await?;
                let manifest: MojangManifest = serde_json::from_str(&cached)?;
                return Ok(manifest);
            }
            match other {
                Ok(r) => bail!("Mojang manifest returned HTTP {}", r.status()),
                Err(e) => Err(e).context("failed to fetch Mojang manifest v2"),
            }
        }
    }
}

/// Ensure `/data/tools/vineflower-1.12.0.jar` exists and matches the official SHA-256.
pub async fn ensure_vineflower_jar(http: &reqwest::Client, data_dir: &Path) -> Result<PathBuf> {
    let tools_dir = data_dir.join("tools");
    tokio::fs::create_dir_all(&tools_dir).await?;
    let vf_path = tools_dir.join(format!("vineflower-{VINEFLOWER_VERSION}.jar"));

    if vf_path.is_file() {
        let existing = tokio::fs::read(&vf_path).await?;
        if hex::encode(Sha256::digest(&existing)) == VINEFLOWER_SHA256 {
            return Ok(vf_path);
        }
        tracing::warn!(
            path = %vf_path.display(),
            "existing Vineflower JAR checksum mismatch; re-downloading"
        );
    }

    tracing::info!(url = VINEFLOWER_URL, "downloading Vineflower {VINEFLOWER_VERSION}");
    let resp = http
        .get(VINEFLOWER_URL)
        .send()
        .await
        .context("failed to download Vineflower")?;
    if !resp.status().is_success() {
        bail!("Vineflower download returned HTTP {}", resp.status());
    }
    let bytes = resp.bytes().await?;
    let actual_sha = hex::encode(Sha256::digest(&bytes));
    if actual_sha != VINEFLOWER_SHA256 {
        bail!(
            "Vineflower SHA-256 verification failed: expected {VINEFLOWER_SHA256}, got {actual_sha}"
        );
    }

    let tmp = vf_path.with_extension("jar.part");
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, &vf_path).await?;
    Ok(vf_path)
}

/// Download and SHA-1 verify `client.jar` for `version` into `{data_dir}/cache/minecraft/{version}/client.jar`.
/// Returns `(client_jar_path, client_sha256)`.
pub async fn ensure_minecraft_client_jar(
    http: &reqwest::Client,
    data_dir: &Path,
    version: &str,
) -> Result<(PathBuf, String)> {
    let manifest = fetch_mojang_manifest(http, data_dir).await?;
    let entry = manifest
        .versions
        .iter()
        .find(|v| v.id == version)
        .ok_or_else(|| anyhow!("Minecraft version '{version}' not found in Mojang manifest"))?;

    let meta_resp = http
        .get(&entry.url)
        .send()
        .await
        .with_context(|| format!("failed to fetch version metadata {}", entry.url))?;
    if !meta_resp.status().is_success() {
        bail!("version metadata returned HTTP {}", meta_resp.status());
    }
    let meta: VersionMetaJson = meta_resp.json().await?;

    let ver_dir = data_dir.join("cache").join("minecraft").join(version);
    tokio::fs::create_dir_all(&ver_dir).await?;
    let client_jar_path = ver_dir.join("client.jar");

    let need_download = if client_jar_path.is_file() {
        let bytes = tokio::fs::read(&client_jar_path).await?;
        let sha1 = hex::encode(Sha1::digest(&bytes));
        sha1 != meta.downloads.client.sha1
    } else {
        true
    };

    if need_download {
        let resp = http
            .get(&meta.downloads.client.url)
            .send()
            .await
            .context("failed to download client.jar")?;
        if !resp.status().is_success() {
            bail!("client.jar download returned HTTP {}", resp.status());
        }
        let bytes = resp.bytes().await?;
        let actual_sha1 = hex::encode(Sha1::digest(&bytes));
        if actual_sha1 != meta.downloads.client.sha1 {
            bail!(
                "client.jar SHA-1 mismatch: expected {}, got {}",
                meta.downloads.client.sha1,
                actual_sha1
            );
        }
        let tmp = client_jar_path.with_extension("jar.part");
        tokio::fs::write(&tmp, &bytes).await?;
        tokio::fs::rename(&tmp, &client_jar_path).await?;
    }

    let client_bytes = tokio::fs::read(&client_jar_path).await?;
    let client_sha256 = hex::encode(Sha256::digest(&client_bytes));
    Ok((client_jar_path, client_sha256))
}

/// Decompile `client_jar_path` into `sources_jar_path` using Vineflower (via an atomic `.part.jar`
/// file) with immediate subprocess termination on cancellation.
pub async fn run_vineflower_decompile(
    vf_jar: &Path,
    client_jar_path: &Path,
    sources_jar_path: &Path,
    vineflower_xmx: &str,
    vineflower_threads: Option<usize>,
    cancel: &JobCancelToken,
) -> Result<()> {
    let cpus = vineflower_threads
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(2)
        })
        .max(1)
        .to_string();

    let tmp_sources_jar = sources_jar_path.with_file_name("client-sources.part.jar");
    if tmp_sources_jar.exists() {
        let _ = tokio::fs::remove_file(&tmp_sources_jar).await;
    }

    let child = Command::new("java")
        .arg(format!("-Xmx{vineflower_xmx}"))
        .arg("-jar")
        .arg(vf_jar)
        .arg("-dgs=1")
        .arg("-rsy=1")
        .arg("-ind=    ")
        .arg(format!("-thr={cpus}"))
        .arg(client_jar_path)
        .arg(&tmp_sources_jar)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("failed to invoke Java 25 JRE for Vineflower decompilation")?;

    let output = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = tokio::fs::remove_file(&tmp_sources_jar).await;
            bail!("Stopped by user");
        }
        res = child.wait_with_output() => {
            res.context("failed while waiting for Vineflower Java process")?
        }
    };

    if !output.status.success() {
        let _ = tokio::fs::remove_file(&tmp_sources_jar).await;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "Vineflower exited with {}: {} {}",
            output.status,
            stderr.chars().take(1000).collect::<String>(),
            stdout.chars().take(500).collect::<String>()
        );
    }

    tokio::fs::rename(&tmp_sources_jar, sources_jar_path)
        .await
        .context("failed to finalize decompiled client-sources.jar")?;
    Ok(())
}

/// Removes temporary partial download/decompile files left behind by a cancelled or interrupted run.
pub async fn cleanup_partial_files(data_dir: &Path, version: &str) -> Result<()> {
    let ver_dir = data_dir.join("cache").join("minecraft").join(version);
    for name in ["client.jar.part", "client-sources.part.jar"] {
        let p = ver_dir.join(name);
        if p.exists() {
            let _ = tokio::fs::remove_file(&p).await;
        }
    }
    Ok(())
}

/// Full 3-pass Minecraft 26.x unobfuscated indexing pipeline:
/// 1. Manifest resolution + SHA-1 verified client.jar download + unobfuscated verification
/// 2. Pass 1: Fast Java 25 bytecode indexing via `ristretto_classfile` (40%)
/// 3. Pass 2: Vineflower 1.12.0 decompilation via Java 25 JRE under single-permit semaphore (80%)
/// 4. Pass 3: AST enrichment via `tree-sitter-java` + `assets/minecraft/` & `data/minecraft/` resources (100%)
pub async fn run_minecraft_index(
    worker: &WorkerPool,
    job_id: Uuid,
    version: &str,
    force: bool,
) -> Result<SourceRecord> {
    run_minecraft_index_cancellable(worker, job_id, version, force, &JobCancelToken::new()).await
}

pub async fn run_minecraft_index_cancellable(
    worker: &WorkerPool,
    job_id: Uuid,
    version: &str,
    force: bool,
    cancel: &JobCancelToken,
) -> Result<SourceRecord> {
    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        5,
        &format!("Resolving Mojang manifest for Minecraft {version}"),
    )
    .await?;

    let existing = sources::get_source_by_key(&worker.pool, "vanilla", "minecraft", version).await?;
    let source = sources::upsert_source(
        &worker.pool,
        "vanilla",
        "minecraft",
        version,
        None,
        "indexing",
    )
    .await?;

    let result = run_minecraft_index_inner(
        worker,
        job_id,
        version,
        force,
        existing.as_ref(),
        source.id,
        cancel,
    )
    .await;

    if let Err(err) = &result {
        let msg = if cancel.is_cancelled() {
            "Indexing stopped by user".to_string()
        } else {
            format!("{err:#}")
        };
        let _ = sources::mark_source_failed(&worker.pool, source.id, &msg).await;
    }
    result
}

async fn run_minecraft_index_inner(
    worker: &WorkerPool,
    job_id: Uuid,
    version: &str,
    force: bool,
    existing: Option<&SourceRecord>,
    source_id: i32,
    cancel: &JobCancelToken,
) -> Result<SourceRecord> {
    let manifest = fetch_mojang_manifest(&worker.http, &worker.data_dir).await?;
    let entry = manifest
        .versions
        .iter()
        .find(|v| v.id == version)
        .ok_or_else(|| anyhow!("Minecraft version '{version}' not found in Mojang manifest"))?;

    let meta_resp = worker
        .http
        .get(&entry.url)
        .send()
        .await
        .with_context(|| format!("failed to fetch version metadata {}", entry.url))?;
    if !meta_resp.status().is_success() {
        bail!("version metadata returned HTTP {}", meta_resp.status());
    }
    let meta: VersionMetaJson = meta_resp.json().await?;

    let ver_dir = worker.data_dir.join("cache").join("minecraft").join(version);
    tokio::fs::create_dir_all(&ver_dir).await?;
    let client_jar_path = ver_dir.join("client.jar");
    let sources_jar_path = ver_dir.join("client-sources.jar");

    // Download client.jar if missing or SHA-1 mismatch
    let need_download = if client_jar_path.is_file() {
        let bytes = tokio::fs::read(&client_jar_path).await?;
        let sha1 = hex::encode(Sha1::digest(&bytes));
        sha1 != meta.downloads.client.sha1
    } else {
        true
    };

    if need_download {
        jobs::update_job_progress(
            &worker.pool,
            &worker.bus,
            job_id,
            "running",
            12,
            &format!("Downloading Minecraft {version} client.jar"),
        )
        .await?;

        let resp = worker
            .http
            .get(&meta.downloads.client.url)
            .send()
            .await
            .context("failed to download client.jar")?;
        if !resp.status().is_success() {
            bail!("client.jar download returned HTTP {}", resp.status());
        }
        let bytes = resp.bytes().await?;
        let actual_sha1 = hex::encode(Sha1::digest(&bytes));
        if actual_sha1 != meta.downloads.client.sha1 {
            bail!(
                "client.jar SHA-1 mismatch: expected {}, got {}",
                meta.downloads.client.sha1,
                actual_sha1
            );
        }
        let tmp = client_jar_path.with_extension("jar.part");
        tokio::fs::write(&tmp, &bytes).await?;
        tokio::fs::rename(&tmp, &client_jar_path).await?;
    }

    let client_bytes = tokio::fs::read(&client_jar_path).await?;
    let client_sha256 = hex::encode(Sha256::digest(&client_bytes));
    drop(client_bytes);

    if !force
        && let Some(prev) = existing
        && prev.status == "ready"
        && prev.sha256 == client_sha256
        && sources_jar_path.is_file()
    {
        let restored = sources::mark_source_ready(
            &worker.pool,
            source_id,
            &client_sha256,
            Some(&sources_jar_path.to_string_lossy()),
            Some(&client_jar_path.to_string_lossy()),
            prev.symbol_count,
        )
        .await?;
        jobs::update_job_progress(
            &worker.pool,
            &worker.bus,
            job_id,
            "succeeded",
            100,
            &format!("Skipped re-indexing Minecraft {version} (SHA-256 unchanged)"),
        )
        .await?;
        return Ok(restored);
    }

    // Step 2 & Pass 1: Verify unobfuscated + parse Java 25 bytecode
    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        20,
        &format!("Pass 1: Verifying unobfuscated JAR & indexing Java 25 bytecode for {version}"),
    )
    .await?;

    let jar_for_pass1 = client_jar_path.clone();
    let version_owned = version.to_string();
    let cancel_pass1 = cancel.clone();
    let (bytecode_symbols, resources) = tokio::task::spawn_blocking(move || {
        extract_minecraft_bytecode_and_resources(&jar_for_pass1, &version_owned, &cancel_pass1)
    })
    .await
    .context("Pass 1 bytecode task panicked")??;

    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    sources::replace_source_symbols(&worker.pool, source_id, &bytecode_symbols).await?;
    sources::replace_source_resources(&worker.pool, source_id, &resources).await?;

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        40,
        &format!(
            "Pass 1 complete: {} bytecode symbols & {} resources. Preparing Vineflower...",
            bytecode_symbols.len(),
            resources.len()
        ),
    )
    .await?;

    // Pass 2: Vineflower 1.12.0 decompilation (guarded by single-permit semaphore)
    let vf_jar = ensure_vineflower_jar(&worker.http, &worker.data_dir).await?;
    let need_decompile = force || !sources_jar_path.is_file();

    if need_decompile {
        let _vf_permit = worker
            .vineflower_semaphore
            .clone()
            .acquire_owned()
            .await
            .context("vineflower semaphore closed")?;

        if cancel.is_cancelled() {
            bail!("Stopped by user");
        }

        jobs::update_job_progress(
            &worker.pool,
            &worker.bus,
            job_id,
            "running",
            45,
            &format!("Pass 2: Decompiling Minecraft {version} with Vineflower {VINEFLOWER_VERSION}"),
        )
        .await?;

        run_vineflower_decompile(
            &vf_jar,
            &client_jar_path,
            &sources_jar_path,
            &worker.vineflower_xmx,
            worker.vineflower_threads,
            cancel,
        )
        .await?;
    }

    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        80,
        "Pass 3: Enriching symbols with tree-sitter-java AST from client-sources.jar",
    )
    .await?;

    // Pass 3: AST enrichment from client-sources.jar
    let src_jar_for_pass3 = sources_jar_path.clone();
    let cancel_pass3 = cancel.clone();
    let merged_symbols = tokio::task::spawn_blocking(move || -> Result<Vec<ExtractedSymbol>> {
        let ast_symbols = extract_minecraft_ast(&src_jar_for_pass3, &cancel_pass3)?;
        Ok(sources::merge_bytecode_and_ast_symbols(
            bytecode_symbols,
            ast_symbols,
        ))
    })
    .await
    .context("Pass 3 AST task panicked")??;

    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    let sym_count = sources::replace_source_symbols(&worker.pool, source_id, &merged_symbols).await?;

    let ready = sources::mark_source_ready(
        &worker.pool,
        source_id,
        &client_sha256,
        Some(&sources_jar_path.to_string_lossy()),
        Some(&client_jar_path.to_string_lossy()),
        sym_count,
    )
    .await?;

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "succeeded",
        100,
        &format!(
            "Indexed Minecraft {version} ({sym_count} symbols, {} resources)",
            resources.len()
        ),
    )
    .await?;

    Ok(ready)
}

pub fn extract_minecraft_bytecode_and_resources(
    client_jar: &Path,
    version: &str,
    cancel: &JobCancelToken,
) -> Result<(Vec<ExtractedSymbol>, Vec<ExtractedResource>)> {
    let file = std::fs::File::open(client_jar)?;
    let mut archive = zip::ZipArchive::new(file)?;

    // Check unobfuscated: Minecraft 26.x ships official `net/minecraft/...` class names directly.
    let mut mc_class_count = 0usize;
    let mut top_level_obf_count = 0usize;
    for i in 0..archive.len() {
        if i % 256 == 0 && cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name();
            if name.ends_with(".class") {
                if name.starts_with("net/minecraft/") {
                    mc_class_count += 1;
                } else if !name.contains('/') && name.len() <= 10 {
                    top_level_obf_count += 1;
                }
            }
        }
    }

    if mc_class_count < 100 || top_level_obf_count > 500 {
        bail!(
            "Minecraft {version} client.jar is obfuscated ({mc_class_count} net/minecraft classes, {top_level_obf_count} obfuscated root classes); unobfuscated Minecraft 26.x JARs are required"
        );
    }

    let mut symbols = Vec::with_capacity(mc_class_count * 10);
    let mut resources = Vec::new();

    for i in 0..archive.len() {
        if i % 128 == 0 && cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        if name.ends_with(".class")
            && (name.starts_with("net/minecraft/") || name.starts_with("com/mojang/"))
            && !name.ends_with("module-info.class")
        {
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut bytes).is_ok()
                && let Ok(syms) = parse_class_bytes_to_symbols(&bytes, "")
            {
                symbols.extend(syms);
            }
        } else if name.starts_with("assets/minecraft/") || name.starts_with("data/minecraft/") {
            let text = if name.ends_with(".json") {
                let mut s = String::new();
                entry.read_to_string(&mut s).ok().map(|_| s)
            } else {
                None
            };
            if let Some(res) = extract_resource_from_file(&name, text.as_deref()) {
                resources.push(res);
            }
        }
    }

    Ok((symbols, resources))
}

pub fn extract_minecraft_ast(
    sources_jar: &Path,
    cancel: &JobCancelToken,
) -> Result<Vec<ExtractedSymbol>> {
    let file = std::fs::File::open(sources_jar)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut symbols = Vec::new();

    for i in 0..archive.len() {
        if i % 64 == 0 && cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();
        if name.ends_with(".java")
            && (name.starts_with("net/minecraft/") || name.starts_with("com/mojang/"))
        {
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok()
                && let Ok(parsed) = parse_java_source(&name, &text)
            {
                symbols.extend(parsed.symbols);
            }
        }
    }

    Ok(symbols)
}
