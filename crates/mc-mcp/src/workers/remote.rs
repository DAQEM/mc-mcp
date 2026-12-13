use crate::api::worker::{ClaimedJobResponse, WorkerRepositoryInfo};
use crate::config::WatchProjectConfig;
use crate::db::sources::merge_bytecode_and_ast_symbols;
use crate::workers::{
    JobCancelToken,
    maven::{self, MavenIndexRequest},
    minecraft,
};
use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use mc_mcp_core::model::{
    ExtractedHook, ExtractedResource, ExtractedSymbol, RepositoryRecord, SourceRecord,
};
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

const SYMBOL_BATCH_SIZE: usize = 4_000;
const HOOK_BATCH_SIZE: usize = 2_000;
const RESOURCE_BATCH_SIZE: usize = 2_000;

#[derive(Debug, Clone)]
pub struct RemoteWorkerOptions {
    pub server: Option<String>,
    pub token: String,
    pub worker_name: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub vineflower_xmx: String,
    pub vineflower_threads: Option<usize>,
    pub poll_interval_secs: u64,
    pub once: bool,
}

#[derive(Debug, Deserialize)]
struct ClaimEnvelope {
    claimed: Option<ClaimedJobResponse>,
}

#[derive(Debug, Deserialize)]
struct HeartbeatResponse {
    cancelled: bool,
}

#[derive(Debug, Deserialize)]
struct PrepareResponse {
    source: SourceRecord,
    existing: Option<SourceRecord>,
}

#[derive(Debug, Deserialize)]
struct ArtifactUploadResponse {
    path: String,
}

pub async fn run_remote_worker(opts: RemoteWorkerOptions) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let proj_cfg = WatchProjectConfig::load_or_detect(&cwd);

    let server = opts
        .server
        .or(proj_cfg.server)
        .ok_or_else(|| anyhow!("--server (or MC_MCP_SERVER / mc-mcp.toml) is required"))?
        .trim_end_matches('/')
        .to_string();

    let worker_id = opts
        .worker_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_worker_name);

    let data_dir = opts.data_dir.unwrap_or_else(default_worker_data_dir);
    tokio::fs::create_dir_all(&data_dir)
        .await
        .with_context(|| format!("failed to create worker cache dir {}", data_dir.display()))?;

    let api_http = reqwest::Client::builder()
        .user_agent(format!("mc-mcp-worker/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        .build()
        .context("failed to build worker API HTTP client")?;

    let dl_http = reqwest::Client::builder()
        .user_agent(format!("mc-mcp-worker/{}", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(180))
        .build()
        .context("failed to build download HTTP client")?;

    let poll_interval = Duration::from_secs(opts.poll_interval_secs.max(1));

    tracing::info!(
        server = %server,
        worker_id = %worker_id,
        data_dir = %data_dir.display(),
        vineflower_xmx = %opts.vineflower_xmx,
        vineflower_threads = ?opts.vineflower_threads,
        once = opts.once,
        "mc-mcp remote worker started; polling for queued jobs"
    );

    let mut processed = 0usize;
    loop {
        let claimed = tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("received Ctrl+C; stopping remote worker");
                break;
            }
            res = claim_next_job(&api_http, &server, &opts.token, &worker_id) => {
                match res {
                    Ok(c) => c,
                    Err(err) => {
                        tracing::warn!(error = %err, "failed to poll server for jobs; retrying");
                        tokio::select! {
                            _ = tokio::signal::ctrl_c() => break,
                            _ = tokio::time::sleep(poll_interval) => continue,
                        }
                    }
                }
            }
        };

        let Some(claimed) = claimed else {
            if opts.once {
                tracing::info!(processed, "no more queued jobs; exiting (--once)");
                break;
            }
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {
                    tracing::info!("received Ctrl+C; stopping remote worker");
                    break;
                }
                _ = tokio::time::sleep(poll_interval) => continue,
            }
        };

        let job_id = claimed.job.id;
        tracing::info!(
            %job_id,
            job_type = %claimed.job.job_type,
            target = %claimed.job.target_label,
            "claimed indexing job from server"
        );

        let cancel = JobCancelToken::new();
        let progress = Arc::new(Mutex::new((
            5i16,
            format!("Starting {} on remote worker '{}'", claimed.job.target_label, worker_id),
        )));
        let source_id_holder: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));

        // Background heartbeat loop: pushes progress updates and checks for Web UI cancellation
        let hb_http = api_http.clone();
        let hb_server = server.clone();
        let hb_token = opts.token.clone();
        let hb_progress = progress.clone();
        let hb_cancel = cancel.clone();
        let hb_task = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            loop {
                interval.tick().await;
                if hb_cancel.is_cancelled() {
                    break;
                }
                let (pct, msg) = hb_progress
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                match send_heartbeat(&hb_http, &hb_server, &hb_token, job_id, pct, &msg).await {
                    Ok(true) => {
                        tracing::info!(%job_id, "server signalled job cancellation; stopping locally");
                        hb_cancel.cancel();
                        break;
                    }
                    Ok(false) => {}
                    Err(err) => {
                        tracing::debug!(%job_id, error = %err, "heartbeat request failed");
                    }
                }
            }
        });

        let mut interrupted_by_sigint = false;
        let run_result = tokio::select! {
            biased;
            _ = tokio::signal::ctrl_c() => {
                interrupted_by_sigint = true;
                tracing::warn!(%job_id, "Ctrl+C received during active job; killing local subprocess and releasing job back to queue");
                cancel.cancel();
                Err(anyhow!("worker interrupted by Ctrl+C"))
            }
            res = execute_claimed_job(
                &api_http,
                &dl_http,
                &server,
                &opts.token,
                &worker_id,
                &data_dir,
                &opts.vineflower_xmx,
                opts.vineflower_threads,
                &claimed,
                &cancel,
                &progress,
                &source_id_holder,
            ) => res,
        };

        hb_task.abort();
        let sid = *source_id_holder.lock().unwrap_or_else(|e| e.into_inner());

        if interrupted_by_sigint {
            if claimed.job.job_type == "index_minecraft"
                && let Some(ver) = extract_mc_version(&claimed)
            {
                let _ = minecraft::cleanup_partial_files(&data_dir, &ver).await;
            }
            let _ = release_job(
                &api_http,
                &server,
                &opts.token,
                job_id,
                sid,
                &format!(
                    "Re-queued after remote worker '{}' stopped (waiting for remote worker)",
                    worker_id
                ),
            )
            .await;
            break;
        }

        match run_result {
            Ok(()) => {
                processed += 1;
                tracing::info!(%job_id, target = %claimed.job.target_label, "remote indexing job completed");
            }
            Err(err) if cancel.is_cancelled() => {
                if claimed.job.job_type == "index_minecraft"
                    && let Some(ver) = extract_mc_version(&claimed)
                {
                    let _ = minecraft::cleanup_partial_files(&data_dir, &ver).await;
                }
                tracing::info!(%job_id, reason = %err, "job stopped after cancellation");
            }
            Err(err) => {
                tracing::error!(%job_id, error = %err, "remote indexing job failed");
                let _ = fail_job(&api_http, &server, &opts.token, job_id, sid, &format!("{err:#}"))
                    .await;
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn execute_claimed_job(
    api_http: &reqwest::Client,
    dl_http: &reqwest::Client,
    server: &str,
    token: &str,
    worker_id: &str,
    data_dir: &Path,
    vineflower_xmx: &str,
    vineflower_threads: Option<usize>,
    claimed: &ClaimedJobResponse,
    cancel: &JobCancelToken,
    progress: &Arc<Mutex<(i16, String)>>,
    source_id_holder: &Arc<Mutex<Option<i32>>>,
) -> Result<()> {
    match claimed.job.job_type.as_str() {
        "index_minecraft" => {
            run_remote_minecraft_job(
                api_http,
                dl_http,
                server,
                token,
                worker_id,
                data_dir,
                vineflower_xmx,
                vineflower_threads,
                claimed,
                cancel,
                progress,
                source_id_holder,
            )
            .await
        }
        "index_maven" => {
            run_remote_maven_job(
                api_http,
                dl_http,
                server,
                token,
                worker_id,
                data_dir,
                claimed,
                cancel,
                progress,
                source_id_holder,
            )
            .await
        }
        other => bail!("unsupported remote job_type '{other}'"),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_remote_minecraft_job(
    api_http: &reqwest::Client,
    dl_http: &reqwest::Client,
    server: &str,
    token: &str,
    worker_id: &str,
    data_dir: &Path,
    vineflower_xmx: &str,
    vineflower_threads: Option<usize>,
    claimed: &ClaimedJobResponse,
    cancel: &JobCancelToken,
    progress: &Arc<Mutex<(i16, String)>>,
    source_id_holder: &Arc<Mutex<Option<i32>>>,
) -> Result<()> {
    let job_id = claimed.job.id;
    let version = extract_mc_version(claimed)
        .ok_or_else(|| anyhow!("missing Minecraft version in job payload"))?;
    let force = claimed
        .payload
        .get("force")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        8,
        format!("Downloading Minecraft {version} client.jar on '{worker_id}'"),
    )
    .await?;

    let prep = prepare_source(api_http, server, token, job_id, "vanilla", "minecraft", &version, None).await?;
    *source_id_holder.lock().unwrap_or_else(|e| e.into_inner()) = Some(prep.source.id);

    let (client_jar_path, client_sha256) =
        minecraft::ensure_minecraft_client_jar(dl_http, data_dir, &version).await?;
    let sources_jar_path = client_jar_path.with_file_name("client-sources.jar");

    if !force
        && let Some(prev) = prep.existing.as_ref().or(claimed.existing_source.as_ref())
        && prev.status == "ready"
        && prev.sha256 == client_sha256
        && prev.sources_jar_path.is_some()
        && prev.binary_jar_path.is_some()
    {
        complete_job(
            api_http,
            server,
            token,
            job_id,
            prep.source.id,
            &client_sha256,
            prev.sources_jar_path.as_deref(),
            prev.binary_jar_path.as_deref(),
            prev.symbol_count,
            &[],
            &format!("Skipped re-indexing Minecraft {version} (SHA-256 unchanged)"),
        )
        .await?;
        return Ok(());
    }

    // Pass 1: Java 25 bytecode + resources
    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        20,
        format!("Pass 1 ({worker_id}): Indexing Java 25 bytecode & resources for {version}"),
    )
    .await?;

    let jar_for_pass1 = client_jar_path.clone();
    let ver_owned = version.clone();
    let cancel_p1 = cancel.clone();
    let (bytecode_symbols, resources) = tokio::task::spawn_blocking(move || {
        minecraft::extract_minecraft_bytecode_and_resources(&jar_for_pass1, &ver_owned, &cancel_p1)
    })
    .await
    .context("Pass 1 bytecode task panicked")??;

    // Pass 2: Vineflower decompilation on PC
    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        40,
        format!(
            "Pass 1 done ({} symbols). Preparing Vineflower on '{worker_id}'...",
            bytecode_symbols.len()
        ),
    )
    .await?;

    let vf_jar = minecraft::ensure_vineflower_jar(dl_http, data_dir).await?;
    let need_decompile = force || !sources_jar_path.is_file();
    if need_decompile {
        report_progress(
            api_http,
            server,
            token,
            job_id,
            progress,
            cancel,
            45,
            format!(
                "Pass 2 ({worker_id}): Decompiling Minecraft {version} with Vineflower {}",
                minecraft::VINEFLOWER_VERSION
            ),
        )
        .await?;

        minecraft::run_vineflower_decompile(
            &vf_jar,
            &client_jar_path,
            &sources_jar_path,
            vineflower_xmx,
            vineflower_threads,
            cancel,
        )
        .await?;
    }

    // Pass 3: tree-sitter AST enrichment on PC
    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        75,
        format!("Pass 3 ({worker_id}): Enriching symbols with tree-sitter-java AST"),
    )
    .await?;

    let src_jar_p3 = sources_jar_path.clone();
    let cancel_p3 = cancel.clone();
    let merged_symbols = tokio::task::spawn_blocking(move || -> Result<Vec<ExtractedSymbol>> {
        let ast_symbols = minecraft::extract_minecraft_ast(&src_jar_p3, &cancel_p3)?;
        Ok(merge_bytecode_and_ast_symbols(bytecode_symbols, ast_symbols))
    })
    .await
    .context("Pass 3 AST task panicked")??;

    // Upload JARs to VPS (streamed directly to disk)
    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        85,
        format!("Uploading client.jar & client-sources.jar to server from '{worker_id}'"),
    )
    .await?;

    let remote_client_path = upload_artifact(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        "client",
        &client_jar_path,
        cancel,
    )
    .await?;
    let remote_sources_path = upload_artifact(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        "sources",
        &sources_jar_path,
        cancel,
    )
    .await?;

    // Stream symbols & resources in small batches to VPS Postgres
    upload_index_in_batches(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        &merged_symbols,
        &[],
        &resources,
        progress,
        cancel,
        worker_id,
    )
    .await?;

    complete_job(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        &client_sha256,
        Some(&remote_sources_path),
        Some(&remote_client_path),
        merged_symbols.len() as i32,
        &[],
        &format!(
            "Indexed Minecraft {version} ({} symbols, {} resources) via remote worker '{worker_id}'",
            merged_symbols.len(),
            resources.len()
        ),
    )
    .await?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_remote_maven_job(
    api_http: &reqwest::Client,
    dl_http: &reqwest::Client,
    server: &str,
    token: &str,
    worker_id: &str,
    data_dir: &Path,
    claimed: &ClaimedJobResponse,
    cancel: &JobCancelToken,
    progress: &Arc<Mutex<(i16, String)>>,
    source_id_holder: &Arc<Mutex<Option<i32>>>,
) -> Result<()> {
    let job_id = claimed.job.id;
    let req: MavenIndexRequest = serde_json::from_value(claimed.payload.clone())
        .context("invalid MavenIndexRequest in job payload")?;
    let repo_info: WorkerRepositoryInfo = claimed
        .repository
        .clone()
        .ok_or_else(|| anyhow!("repository '{}' not found on server", req.repository_name))?;

    let repo = RepositoryRecord {
        id: repo_info.id,
        name: repo_info.name,
        base_url: repo_info.base_url,
        repository_path: repo_info.repository_path,
        repo_type: repo_info.repo_type,
        auto_index_groups: serde_json::json!([]),
        has_auth: repo_info.auth_header.is_some(),
        auth_header: repo_info.auth_header,
        created_at: Utc::now(),
    };

    let version = match req.version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => v.to_string(),
        None => {
            report_progress(
                api_http,
                server,
                token,
                job_id,
                progress,
                cancel,
                10,
                format!(
                    "Resolving latest version for {}:{} on '{worker_id}'",
                    req.group_id, req.artifact_id
                ),
            )
            .await?;
            let versions =
                maven::list_artifact_versions(dl_http, &repo, &req.group_id, &req.artifact_id)
                    .await?;
            versions.latest.ok_or_else(|| {
                anyhow!(
                    "no versions found for {}:{} in {}",
                    req.group_id,
                    req.artifact_id,
                    repo.name
                )
            })?
        }
    };

    let origin = format!("{}:{}", req.group_id.trim(), req.artifact_id.trim());
    let group_path = req.group_id.trim().replace('.', "/");
    let artifact = req.artifact_id.trim();

    let prep = prepare_source(
        api_http,
        server,
        token,
        job_id,
        "maven",
        &origin,
        &version,
        Some(repo.id),
    )
    .await?;
    *source_id_holder.lock().unwrap_or_else(|e| e.into_inner()) = Some(prep.source.id);

    let cache_dir = data_dir
        .join("cache")
        .join("maven")
        .join(&repo.name)
        .join(&group_path)
        .join(artifact)
        .join(&version);
    tokio::fs::create_dir_all(&cache_dir).await?;

    let base_gav_url = format!(
        "{}/{}/{}/{}",
        maven::repo_root_url(&repo),
        maven::encode_url_path_segments(&group_path),
        urlencoding::encode(artifact),
        urlencoding::encode(&version)
    );
    let sources_filename = format!("{artifact}-{version}-sources.jar");
    let binary_filename = format!("{artifact}-{version}.jar");
    let sources_url = format!("{base_gav_url}/{}", urlencoding::encode(&sources_filename));
    let binary_url = format!("{base_gav_url}/{}", urlencoding::encode(&binary_filename));

    let sources_path = cache_dir.join(&sources_filename);
    let binary_path = cache_dir.join(&binary_filename);
    let sources_tmp = cache_dir.join(format!("{sources_filename}.dl"));
    let binary_tmp = cache_dir.join(format!("{binary_filename}.dl"));

    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        20,
        format!("Downloading {origin}:{version} archives on '{worker_id}'"),
    )
    .await?;

    let mut has_sources =
        maven::download_optional_file(dl_http, &repo, &sources_url, &sources_tmp).await?;
    let has_binary =
        maven::download_optional_file(dl_http, &repo, &binary_url, &binary_tmp).await?;

    if !has_sources && !has_binary {
        bail!("neither -sources.jar nor .jar found for {origin}:{version} at {base_gav_url}");
    }

    let mut hasher = Sha256::new();
    hasher.update(b"jij-v2:");
    if has_sources {
        let b = tokio::fs::read(&sources_tmp).await?;
        hasher.update(b"sources:");
        hasher.update(&b);
    }
    if has_binary {
        let b = tokio::fs::read(&binary_tmp).await?;
        hasher.update(b"binary:");
        hasher.update(&b);
    }
    let combined_sha = hex::encode(hasher.finalize());

    if !req.force
        && let Some(prev) = prep.existing.as_ref().or(claimed.existing_source.as_ref())
        && prev.status == "ready"
        && prev.sha256 == combined_sha
    {
        let _ = tokio::fs::remove_file(&sources_tmp).await;
        let _ = tokio::fs::remove_file(&binary_tmp).await;
        complete_job(
            api_http,
            server,
            token,
            job_id,
            prep.source.id,
            &combined_sha,
            prev.sources_jar_path.as_deref(),
            prev.binary_jar_path.as_deref(),
            prev.symbol_count,
            &req.profile_slugs,
            &format!("Skipped re-indexing {origin}:{version} (SHA-256 unchanged)"),
        )
        .await?;
        return Ok(());
    }

    if has_sources {
        tokio::fs::rename(&sources_tmp, &sources_path).await?;
    } else {
        let _ = tokio::fs::remove_file(&sources_tmp).await;
    }
    if has_binary {
        tokio::fs::rename(&binary_tmp, &binary_path).await?;
    } else {
        let _ = tokio::fs::remove_file(&binary_tmp).await;
    }

    if has_binary {
        let enriched = maven::enrich_jij_sources_jar(
            dl_http,
            &repo,
            req.group_id.trim(),
            artifact,
            &version,
            &binary_path,
            &sources_path,
            has_sources,
            cancel,
        )
        .await?;
        if enriched.bundled_count > 0 {
            has_sources = true;
            report_progress(
                api_http,
                server,
                token,
                job_id,
                progress,
                cancel,
                40,
                format!(
                    "Bundled {} nested Jar-in-Jar source archives for {origin}:{version} on '{worker_id}'",
                    enriched.bundled_count
                ),
            )
            .await?;
        }
    }

    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        50,
        format!("Parsing {origin}:{version} bytecode, AST, hooks, and resources on '{worker_id}'"),
    )
    .await?;

    let sp_opt = has_sources.then(|| sources_path.clone());
    let bp_opt = has_binary.then(|| binary_path.clone());
    let artifact_owned = artifact.to_string();
    let cancel_extract = cancel.clone();

    let extraction = tokio::task::spawn_blocking(move || {
        maven::extract_maven_archives(
            &artifact_owned,
            sp_opt.as_deref(),
            bp_opt.as_deref(),
            &cancel_extract,
        )
    })
    .await
    .context("maven extraction task panicked")??;

    report_progress(
        api_http,
        server,
        token,
        job_id,
        progress,
        cancel,
        80,
        format!("Uploading {origin}:{version} archives & index from '{worker_id}'"),
    )
    .await?;

    let remote_sources_path = if has_sources {
        Some(
            upload_artifact(
                api_http,
                server,
                token,
                job_id,
                prep.source.id,
                "sources",
                &sources_path,
                cancel,
            )
            .await?,
        )
    } else {
        None
    };

    let remote_binary_path = if has_binary {
        Some(
            upload_artifact(
                api_http,
                server,
                token,
                job_id,
                prep.source.id,
                "binary",
                &binary_path,
                cancel,
            )
            .await?,
        )
    } else {
        None
    };

    upload_index_in_batches(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        &extraction.symbols,
        &extraction.hooks,
        &extraction.resources,
        progress,
        cancel,
        worker_id,
    )
    .await?;

    complete_job(
        api_http,
        server,
        token,
        job_id,
        prep.source.id,
        &combined_sha,
        remote_sources_path.as_deref(),
        remote_binary_path.as_deref(),
        extraction.symbols.len() as i32,
        &req.profile_slugs,
        &format!(
            "Indexed {origin}:{version} ({} symbols, {} hooks, {} resources) via remote worker '{worker_id}'",
            extraction.symbols.len(),
            extraction.hooks.len(),
            extraction.resources.len()
        ),
    )
    .await?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn upload_index_in_batches(
    api_http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: i32,
    symbols: &[ExtractedSymbol],
    hooks: &[ExtractedHook],
    resources: &[ExtractedResource],
    progress: &Arc<Mutex<(i16, String)>>,
    cancel: &JobCancelToken,
    worker_id: &str,
) -> Result<()> {
    let sym_chunks: Vec<&[ExtractedSymbol]> = if symbols.is_empty() {
        vec![]
    } else {
        symbols.chunks(SYMBOL_BATCH_SIZE).collect()
    };
    let hook_chunks: Vec<&[ExtractedHook]> = if hooks.is_empty() {
        vec![]
    } else {
        hooks.chunks(HOOK_BATCH_SIZE).collect()
    };
    let res_chunks: Vec<&[ExtractedResource]> = if resources.is_empty() {
        vec![]
    } else {
        resources.chunks(RESOURCE_BATCH_SIZE).collect()
    };

    let total_batches = (sym_chunks.len() + hook_chunks.len() + res_chunks.len()).max(1);
    let mut batch_idx = 0usize;
    let mut sent_reset = false;

    for chunk in sym_chunks {
        batch_idx += 1;
        let pct = 90 + ((batch_idx * 9) / total_batches) as i16;
        report_progress(
            api_http,
            server,
            token,
            job_id,
            progress,
            cancel,
            pct.min(99),
            format!(
                "Uploading index batch {batch_idx}/{total_batches} ({} symbols) from '{worker_id}'",
                symbols.len()
            ),
        )
        .await?;
        send_ingest_batch(api_http, server, token, job_id, source_id, !sent_reset, chunk, &[], &[])
            .await?;
        sent_reset = true;
    }

    for chunk in hook_chunks {
        batch_idx += 1;
        if cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        send_ingest_batch(api_http, server, token, job_id, source_id, !sent_reset, &[], chunk, &[])
            .await?;
        sent_reset = true;
    }

    for chunk in res_chunks {
        batch_idx += 1;
        let pct = 90 + ((batch_idx * 9) / total_batches) as i16;
        report_progress(
            api_http,
            server,
            token,
            job_id,
            progress,
            cancel,
            pct.min(99),
            format!("Uploading resources batch {batch_idx}/{total_batches} from '{worker_id}'"),
        )
        .await?;
        send_ingest_batch(api_http, server, token, job_id, source_id, !sent_reset, &[], &[], chunk)
            .await?;
        sent_reset = true;
    }

    if !sent_reset {
        send_ingest_batch(api_http, server, token, job_id, source_id, true, &[], &[], &[]).await?;
    }

    Ok(())
}

async fn report_progress(
    api_http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    progress: &Arc<Mutex<(i16, String)>>,
    cancel: &JobCancelToken,
    pct: i16,
    message: String,
) -> Result<()> {
    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }
    {
        let mut g = progress.lock().unwrap_or_else(|e| e.into_inner());
        *g = (pct, message.clone());
    }
    if send_heartbeat(api_http, server, token, job_id, pct, &message).await? {
        cancel.cancel();
        bail!("Stopped by user");
    }
    Ok(())
}

async fn claim_next_job(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    worker_id: &str,
) -> Result<Option<ClaimedJobResponse>> {
    let url = format!("{server}/api/worker/claim");
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "worker_id": worker_id,
            "job_types": ["index_minecraft", "index_maven"],
        }))
        .send()
        .await
        .with_context(|| format!("failed to POST {url}"))?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("claim failed with HTTP {status}: {body}");
    }
    let env: ClaimEnvelope = resp.json().await?;
    Ok(env.claimed)
}

async fn send_heartbeat(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    progress_pct: i16,
    message: &str,
) -> Result<bool> {
    let url = format!("{server}/api/worker/jobs/{job_id}/heartbeat");
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "progress_pct": progress_pct,
            "message": message,
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("heartbeat failed with HTTP {status}: {body}");
    }
    let data: HeartbeatResponse = resp.json().await?;
    Ok(data.cancelled)
}

#[allow(clippy::too_many_arguments)]
async fn prepare_source(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    tier: &str,
    origin: &str,
    version: &str,
    repository_id: Option<i32>,
) -> Result<PrepareResponse> {
    let url = format!("{server}/api/worker/jobs/{job_id}/prepare");
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "tier": tier,
            "origin": origin,
            "version": version,
            "repository_id": repository_id,
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("prepare failed with HTTP {status}: {body}");
    }
    Ok(resp.json().await?)
}

#[allow(clippy::too_many_arguments)]
async fn upload_artifact(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: i32,
    kind: &str,
    local_path: &Path,
    cancel: &JobCancelToken,
) -> Result<String> {
    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }
    let file = tokio::fs::File::open(local_path)
        .await
        .with_context(|| format!("failed to open artifact {}", local_path.display()))?;
    let url = format!(
        "{server}/api/worker/jobs/{job_id}/artifact?source_id={source_id}&kind={}",
        urlencoding::encode(kind)
    );
    let req_fut = http
        .put(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .body(reqwest::Body::from(file))
        .send();

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("Stopped by user"),
        res = req_fut => res.with_context(|| format!("failed uploading artifact {kind}"))?,
    };
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("artifact upload ({kind}) failed with HTTP {status}: {body}");
    }
    let data: ArtifactUploadResponse = resp.json().await?;
    Ok(data.path)
}

#[allow(clippy::too_many_arguments)]
async fn send_ingest_batch(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: i32,
    reset: bool,
    symbols: &[ExtractedSymbol],
    hooks: &[ExtractedHook],
    resources: &[ExtractedResource],
) -> Result<()> {
    let url = format!("{server}/api/worker/jobs/{job_id}/ingest");
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "source_id": source_id,
            "reset": reset,
            "symbols": symbols,
            "hooks": hooks,
            "resources": resources,
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("ingest batch failed with HTTP {status}: {body}");
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn complete_job(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: i32,
    sha256: &str,
    sources_jar_path: Option<&str>,
    binary_jar_path: Option<&str>,
    symbol_count: i32,
    profile_slugs: &[String],
    message: &str,
) -> Result<()> {
    let url = format!("{server}/api/worker/jobs/{job_id}/complete");
    let resp = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "source_id": source_id,
            "sha256": sha256,
            "sources_jar_path": sources_jar_path,
            "binary_jar_path": binary_jar_path,
            "symbol_count": symbol_count,
            "profile_slugs": profile_slugs,
            "message": message,
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        bail!("complete failed with HTTP {status}: {body}");
    }
    Ok(())
}

async fn fail_job(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: Option<i32>,
    error: &str,
) -> Result<()> {
    let url = format!("{server}/api/worker/jobs/{job_id}/fail");
    let _ = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "source_id": source_id,
            "error": error,
        }))
        .send()
        .await?;
    Ok(())
}

async fn release_job(
    http: &reqwest::Client,
    server: &str,
    token: &str,
    job_id: Uuid,
    source_id: Option<i32>,
    message: &str,
) -> Result<()> {
    let url = format!("{server}/api/worker/jobs/{job_id}/release");
    let _ = http
        .post(&url)
        .header(AUTHORIZATION, format!("Bearer {token}"))
        .json(&serde_json::json!({
            "source_id": source_id,
            "message": message,
        }))
        .send()
        .await?;
    Ok(())
}

fn extract_mc_version(claimed: &ClaimedJobResponse) -> Option<String> {
    claimed
        .payload
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            claimed
                .job
                .target_label
                .strip_prefix("minecraft:")
                .map(|s| s.to_string())
        })
        .filter(|s| !s.trim().is_empty())
}

fn default_worker_name() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "pc-worker".to_string())
}

fn default_worker_data_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CACHE_HOME")
        && !xdg.trim().is_empty()
    {
        return PathBuf::from(xdg).join("mc-mcp-worker");
    }
    if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join(".cache").join("mc-mcp-worker");
    }
    PathBuf::from(".mc-mcp-worker")
}
