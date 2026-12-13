pub mod maven;
pub mod minecraft;
pub mod remote;
pub mod workspace;

use crate::db::{
    jobs::{self, JobEventBus},
    sources,
};
use anyhow::{Context, Result, anyhow, bail};
use mc_mcp_core::model::JobRecord;
use sqlx::PgPool;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::{Notify, Semaphore};
use uuid::Uuid;

/// Cooperative + immediate async cancellation handle shared between `WorkerPool`,
/// async job tasks, child processes, and blocking extraction threads.
#[derive(Clone, Default)]
pub struct JobCancelToken {
    flag: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl JobCancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

struct ActiveJobEntry {
    cancel: JobCancelToken,
    source_key: Option<(String, String, String)>,
}

#[derive(Clone)]
pub struct WorkerPool {
    pub pool: PgPool,
    pub http: reqwest::Client,
    pub bus: JobEventBus,
    pub data_dir: PathBuf,
    pub vineflower_xmx: String,
    pub vineflower_threads: Option<usize>,
    pub local_workers: bool,
    pub job_semaphore: Arc<Semaphore>,
    pub vineflower_semaphore: Arc<Semaphore>,
    active_jobs: Arc<Mutex<HashMap<Uuid, ActiveJobEntry>>>,
}

impl WorkerPool {
    pub fn new(
        pool: PgPool,
        bus: JobEventBus,
        data_dir: PathBuf,
        vineflower_xmx: String,
        max_concurrent_jobs: usize,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(format!("mc-mcp/{}", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            pool,
            http,
            bus,
            data_dir,
            vineflower_xmx,
            vineflower_threads: None,
            local_workers: true,
            job_semaphore: Arc::new(Semaphore::new(max_concurrent_jobs.max(1))),
            vineflower_semaphore: Arc::new(Semaphore::new(1)),
            active_jobs: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn with_local_workers(mut self, enabled: bool) -> Self {
        self.local_workers = enabled;
        self
    }

    pub fn with_vineflower_threads(mut self, threads: Option<usize>) -> Self {
        self.vineflower_threads = threads;
        self
    }

    /// Auto-resumes interrupted `queued`/`running` jobs after a server/container restart,
    /// cancels duplicate stale jobs for the same target, and clears orphaned `indexing` sources.
    pub async fn recover_interrupted_jobs(&self) -> Result<usize> {
        let incomplete = jobs::list_incomplete_jobs(&self.pool).await?;
        if incomplete.is_empty() {
            let cleared = sources::reset_stale_indexing_sources(
                &self.pool,
                &[],
                "Interrupted by server restart",
            )
            .await?;
            if cleared > 0 {
                tracing::info!(cleared, "reset orphaned indexing sources on startup");
            }
            return Ok(0);
        }

        // Deduplicate by (job_type, target_label), keeping the most recent entry to resume
        let mut latest_idx_by_key: HashMap<(String, String), usize> = HashMap::new();
        for (idx, item) in incomplete.iter().enumerate() {
            latest_idx_by_key.insert(
                (item.job.job_type.clone(), item.job.target_label.clone()),
                idx,
            );
        }

        let mut resumed = 0usize;
        let mut resuming_source_keys: Vec<(String, String, String)> = Vec::new();

        for (idx, item) in incomplete.into_iter().enumerate() {
            let key = (item.job.job_type.clone(), item.job.target_label.clone());
            if latest_idx_by_key.get(&key).copied() != Some(idx) {
                let _ = jobs::mark_job_cancelled(
                    &self.pool,
                    &self.bus,
                    item.job.id,
                    "Superseded on server restart",
                )
                .await;
                continue;
            }

            match item.job.job_type.as_str() {
                "index_minecraft" => {
                    let version = item
                        .payload
                        .get("version")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                        .or_else(|| {
                            item.job
                                .target_label
                                .strip_prefix("minecraft:")
                                .map(|s| s.to_string())
                        });
                    let force = item
                        .payload
                        .get("force")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);

                    if let Some(version) = version.filter(|v| !v.trim().is_empty()) {
                        let msg = if self.local_workers {
                            format!("Resuming Minecraft {version} indexing after server restart")
                        } else {
                            format!(
                                "Queued Minecraft {version} indexing (waiting for remote worker)"
                            )
                        };
                        let _ = jobs::requeue_job_for_resume(
                            &self.pool,
                            &self.bus,
                            item.job.id,
                            &msg,
                        )
                        .await?;
                        resuming_source_keys.push((
                            "vanilla".to_string(),
                            "minecraft".to_string(),
                            version.clone(),
                        ));
                        if self.local_workers {
                            self.spawn_minecraft_task(item.job.id, version, force);
                        }
                        resumed += 1;
                    } else {
                        let _ = jobs::update_job_progress(
                            &self.pool,
                            &self.bus,
                            item.job.id,
                            "failed",
                            100,
                            "Interrupted by server restart (unknown Minecraft version)",
                        )
                        .await;
                    }
                }
                "index_maven" => {
                    match serde_json::from_value::<maven::MavenIndexRequest>(item.payload.clone()) {
                        Ok(req)
                            if !req.repository_name.trim().is_empty()
                                && !req.group_id.trim().is_empty()
                                && !req.artifact_id.trim().is_empty() =>
                        {
                            let msg = if self.local_workers {
                                format!(
                                    "Resuming Maven indexing for {} after server restart",
                                    item.job.target_label
                                )
                            } else {
                                format!(
                                    "Queued Maven indexing for {} (waiting for remote worker)",
                                    item.job.target_label
                                )
                            };
                            let _ = jobs::requeue_job_for_resume(
                                &self.pool,
                                &self.bus,
                                item.job.id,
                                &msg,
                            )
                            .await?;
                            if let Some(ref ver) = req.version {
                                resuming_source_keys.push((
                                    "maven".to_string(),
                                    format!("{}:{}", req.group_id.trim(), req.artifact_id.trim()),
                                    ver.trim().to_string(),
                                ));
                            }
                            if self.local_workers {
                                self.spawn_maven_task(item.job.id, req);
                            }
                            resumed += 1;
                        }
                        _ => {
                            let _ = jobs::update_job_progress(
                                &self.pool,
                                &self.bus,
                                item.job.id,
                                "failed",
                                100,
                                "Interrupted by server restart (missing saved parameters; re-run from Maven page)",
                            )
                            .await;
                        }
                    }
                }
                _ => {
                    let _ = jobs::update_job_progress(
                        &self.pool,
                        &self.bus,
                        item.job.id,
                        "failed",
                        100,
                        "Interrupted by server restart",
                    )
                    .await;
                }
            }
        }

        let cleared = sources::reset_stale_indexing_sources(
            &self.pool,
            &resuming_source_keys,
            "Interrupted by server restart",
        )
        .await?;

        if resumed > 0 || cleared > 0 {
            tracing::info!(
                resumed,
                cleared_sources = cleared,
                "completed startup indexing job recovery"
            );
        }
        Ok(resumed)
    }

    pub fn set_active_source_key(
        &self,
        job_id: Uuid,
        tier: impl Into<String>,
        origin: impl Into<String>,
        version: impl Into<String>,
    ) {
        let mut active = self.active_jobs.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = active.get_mut(&job_id) {
            entry.source_key = Some((tier.into(), origin.into(), version.into()));
        }
    }

    pub async fn enqueue_minecraft_index(
        &self,
        version: String,
        force: bool,
    ) -> Result<JobRecord> {
        let label = format!("minecraft:{version}");
        let payload = serde_json::json!({
            "version": version,
            "force": force,
        });
        let queued_msg = if self.local_workers {
            format!("Queued Minecraft {version} indexing")
        } else {
            format!("Queued Minecraft {version} indexing (waiting for remote worker)")
        };
        let job = jobs::create_job_with_payload(
            &self.pool,
            &self.bus,
            "index_minecraft",
            &label,
            &queued_msg,
            &payload,
        )
        .await?;

        if self.local_workers {
            self.spawn_minecraft_task(job.id, version, force);
        }
        Ok(job)
    }

    pub async fn enqueue_maven_index(
        &self,
        req: maven::MavenIndexRequest,
    ) -> Result<JobRecord> {
        let ver_display = req.version.as_deref().unwrap_or("latest");
        let label = format!("{}:{}:{}", req.group_id, req.artifact_id, ver_display);
        let payload = serde_json::to_value(&req)?;
        let queued_msg = if self.local_workers {
            format!("Queued Maven indexing for {label}")
        } else {
            format!("Queued Maven indexing for {label} (waiting for remote worker)")
        };
        let job = jobs::create_job_with_payload(
            &self.pool,
            &self.bus,
            "index_maven",
            &label,
            &queued_msg,
            &payload,
        )
        .await?;

        if self.local_workers {
            self.spawn_maven_task(job.id, req);
        }
        Ok(job)
    }

    /// Cancels/kills an active (`queued` or `running`) job, killing any Vineflower subprocess,
    /// cleaning up partial temp files, and resetting any `indexing` source state.
    pub async fn cancel_job(&self, job_id: Uuid) -> Result<Option<JobRecord>> {
        let active_entry = self
            .active_jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&job_id);

        if let Some(ref entry) = active_entry {
            entry.cancel.cancel();
        }

        let cancelled_job = jobs::mark_job_cancelled(
            &self.pool,
            &self.bus,
            job_id,
            "Stopped by user",
        )
        .await?;

        let source_key = active_entry.and_then(|e| e.source_key).or_else(|| {
            cancelled_job
                .as_ref()
                .and_then(infer_source_key_from_job)
        });

        if let Some((tier, origin, version)) = source_key {
            let _ = sources::mark_indexing_source_failed_by_key(
                &self.pool,
                &tier,
                &origin,
                &version,
                "Indexing stopped by user",
            )
            .await;
        }

        if cancelled_job.is_some() {
            tracing::info!(%job_id, "indexing job cancelled by user");
        }
        Ok(cancelled_job)
    }

    /// Stops/kills all currently `queued` and `running` indexing jobs.
    pub async fn cancel_all_jobs(&self) -> Result<Vec<JobRecord>> {
        let incomplete = jobs::list_incomplete_jobs(&self.pool).await?;
        let mut cancelled = Vec::new();
        for item in incomplete {
            if let Some(rec) = self.cancel_job(item.job.id).await? {
                cancelled.push(rec);
            }
        }
        Ok(cancelled)
    }

    /// Restarts/retries an indexing job by ID. If the job is still active, it is killed first,
    /// then re-enqueued using its saved parameters (defaulting to `force = true`).
    pub async fn restart_job(
        &self,
        job_id: Uuid,
        force_override: Option<bool>,
    ) -> Result<JobRecord> {
        let existing = jobs::get_job_with_payload(&self.pool, job_id)
            .await?
            .ok_or_else(|| anyhow!("job {job_id} not found"))?;

        if matches!(existing.job.status.as_str(), "queued" | "running") {
            let _ = self.cancel_job(job_id).await?;
        }

        let force = force_override.unwrap_or(true);

        match existing.job.job_type.as_str() {
            "index_minecraft" => {
                let version = existing
                    .payload
                    .get("version")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        existing
                            .job
                            .target_label
                            .strip_prefix("minecraft:")
                            .map(|s| s.to_string())
                    })
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| anyhow!("unable to determine Minecraft version for job {job_id}"))?;
                self.enqueue_minecraft_index(version, force).await
            }
            "index_maven" => {
                let mut req: maven::MavenIndexRequest =
                    serde_json::from_value(existing.payload).map_err(|_| {
                        anyhow!(
                            "job {job_id} has no saved Maven request payload; re-run it from the Maven page"
                        )
                    })?;
                if req.repository_name.trim().is_empty()
                    || req.group_id.trim().is_empty()
                    || req.artifact_id.trim().is_empty()
                {
                    bail!("job {job_id} has incomplete Maven request payload");
                }
                req.force = force;
                self.enqueue_maven_index(req).await
            }
            other => bail!("job type '{other}' cannot be restarted from the server"),
        }
    }

    fn spawn_minecraft_task(&self, job_id: Uuid, version: String, force: bool) {
        let cancel = JobCancelToken::new();
        let source_key = Some((
            "vanilla".to_string(),
            "minecraft".to_string(),
            version.clone(),
        ));
        {
            let mut active = self.active_jobs.lock().unwrap_or_else(|e| e.into_inner());
            active.insert(
                job_id,
                ActiveJobEntry {
                    cancel: cancel.clone(),
                    source_key: source_key.clone(),
                },
            );
        }

        let worker = self.clone();
        tokio::spawn(async move {
            let outcome = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    Err(anyhow!("Stopped by user"))
                }
                res = async {
                    let _permit = worker
                        .job_semaphore
                        .clone()
                        .acquire_owned()
                        .await
                        .context("job semaphore closed")?;
                    if cancel.is_cancelled() {
                        bail!("Stopped by user");
                    }
                    minecraft::run_minecraft_index_cancellable(&worker, job_id, &version, force, &cancel).await
                } => res.map(|_| ()),
            };

            worker
                .active_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&job_id);

            if cancel.is_cancelled() {
                let _ = minecraft::cleanup_partial_files(&worker.data_dir, &version).await;
                let _ = jobs::mark_job_cancelled(
                    &worker.pool,
                    &worker.bus,
                    job_id,
                    "Stopped by user",
                )
                .await;
                let _ = sources::mark_indexing_source_failed_by_key(
                    &worker.pool,
                    "vanilla",
                    "minecraft",
                    &version,
                    "Indexing stopped by user",
                )
                .await;
            } else if let Err(err) = outcome {
                tracing::error!(job_id = %job_id, version = %version, error = %err, "Minecraft indexing job failed");
                let _ = jobs::update_job_progress(
                    &worker.pool,
                    &worker.bus,
                    job_id,
                    "failed",
                    100,
                    &format!("Failed: {err:#}"),
                )
                .await;
            }
        });
    }

    fn spawn_maven_task(&self, job_id: Uuid, req: maven::MavenIndexRequest) {
        let cancel = JobCancelToken::new();
        let origin = format!("{}:{}", req.group_id.trim(), req.artifact_id.trim());
        let source_key = req
            .version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(|v| ("maven".to_string(), origin.clone(), v.to_string()));
        {
            let mut active = self.active_jobs.lock().unwrap_or_else(|e| e.into_inner());
            active.insert(
                job_id,
                ActiveJobEntry {
                    cancel: cancel.clone(),
                    source_key: source_key.clone(),
                },
            );
        }

        let worker = self.clone();
        let label = format!(
            "{}:{}",
            origin,
            req.version.as_deref().unwrap_or("latest")
        );
        tokio::spawn(async move {
            let outcome = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    Err(anyhow!("Stopped by user"))
                }
                res = async {
                    let _permit = worker
                        .job_semaphore
                        .clone()
                        .acquire_owned()
                        .await
                        .context("job semaphore closed")?;
                    if cancel.is_cancelled() {
                        bail!("Stopped by user");
                    }
                    maven::run_maven_index_cancellable(&worker, job_id, &req, &cancel).await
                } => res.map(|_| ()),
            };

            worker
                .active_jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&job_id);

            if cancel.is_cancelled() {
                let _ = jobs::mark_job_cancelled(
                    &worker.pool,
                    &worker.bus,
                    job_id,
                    "Stopped by user",
                )
                .await;
                if let Some((tier, orig, ver)) = source_key {
                    let _ = sources::mark_indexing_source_failed_by_key(
                        &worker.pool,
                        &tier,
                        &orig,
                        &ver,
                        "Indexing stopped by user",
                    )
                    .await;
                }
            } else if let Err(err) = outcome {
                tracing::error!(job_id = %job_id, label = %label, error = %err, "Maven indexing job failed");
                let _ = jobs::update_job_progress(
                    &worker.pool,
                    &worker.bus,
                    job_id,
                    "failed",
                    100,
                    &format!("Failed: {err:#}"),
                )
                .await;
            }
        });
    }
}

fn infer_source_key_from_job(job: &JobRecord) -> Option<(String, String, String)> {
    match job.job_type.as_str() {
        "index_minecraft" => job
            .target_label
            .strip_prefix("minecraft:")
            .map(|v| ("vanilla".to_string(), "minecraft".to_string(), v.to_string())),
        "index_maven" => {
            let parts: Vec<&str> = job.target_label.splitn(3, ':').collect();
            if parts.len() == 3 && parts[2] != "latest" {
                Some((
                    "maven".to_string(),
                    format!("{}:{}", parts[0], parts[1]),
                    parts[2].to_string(),
                ))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Returns true if an archive entry path points to a nested Jar-in-Jar archive
/// (Fabric `META-INF/jars/*.jar` or NeoForge `META-INF/jarjar/*.jar`).
pub fn is_nested_jar_entry(entry_path: &str) -> bool {
    let normalized = entry_path.trim_start_matches('/');
    normalized.ends_with(".jar")
        && (normalized.starts_with("META-INF/jars/")
            || normalized.starts_with("META-INF/jarjar/"))
}

pub const MAX_NESTED_JAR_DEPTH: usize = 4;

/// Read a UTF-8 text entry from a ZIP/JAR file on disk, supporting both explicit
/// `nested.jar!/inner/path` syntax and recursive fallback lookup inside Jar-in-Jar
/// archives (`META-INF/jars/*.jar` and `META-INF/jarjar/*.jar`).
pub fn read_zip_entry_string(jar_path: &Path, entry_path: &str) -> Result<Option<String>> {
    let Some(bytes) = read_zip_entry_bytes(jar_path, entry_path)? else {
        return Ok(None);
    };
    let s = String::from_utf8(bytes)
        .with_context(|| format!("entry '{}' in {} is not valid UTF-8", entry_path, jar_path.display()))?;
    Ok(Some(s))
}

/// Read raw bytes of an entry from a ZIP/JAR file on disk, supporting both explicit
/// `nested.jar!/inner/path` syntax and recursive fallback lookup inside Jar-in-Jar
/// archives (`META-INF/jars/*.jar` and `META-INF/jarjar/*.jar`).
pub fn read_zip_entry_bytes(jar_path: &Path, entry_path: &str) -> Result<Option<Vec<u8>>> {
    let file = std::fs::File::open(jar_path)
        .with_context(|| format!("failed to open archive {}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("failed to read zip archive {}", jar_path.display()))?;

    let normalized = entry_path.trim_start_matches('/');
    read_zip_entry_bytes_from_archive(&mut archive, normalized, 0)
}

fn read_zip_entry_bytes_from_archive<R: Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    entry_path: &str,
    depth: usize,
) -> Result<Option<Vec<u8>>> {
    let normalized = entry_path.trim_start_matches('/');

    // 1. Direct nested path syntax: `META-INF/jars/foo.jar!/com/example/Foo.java`
    if let Some((outer_jar, inner_path)) = normalized.split_once("!/") {
        if depth >= MAX_NESTED_JAR_DEPTH {
            return Ok(None);
        }
        let nested_bytes = match archive.by_name(outer_jar) {
            Ok(mut entry) => {
                let mut buf = Vec::with_capacity(entry.size() as usize);
                entry.read_to_end(&mut buf)?;
                buf
            }
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let mut nested_archive = match zip::ZipArchive::new(std::io::Cursor::new(nested_bytes)) {
            Ok(a) => a,
            Err(_) => return Ok(None),
        };
        return read_zip_entry_bytes_from_archive(&mut nested_archive, inner_path, depth + 1);
    }

    // 2. Direct top-level lookup (fast path)
    match archive.by_name(normalized) {
        Ok(mut entry) => {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            return Ok(Some(buf));
        }
        Err(zip::result::ZipError::FileNotFound) => {}
        Err(e) => return Err(e.into()),
    }

    // 3. Fallback: recursively search nested Jar-in-Jar entries (`META-INF/jars/*.jar`, `META-INF/jarjar/*.jar`)
    if depth >= MAX_NESTED_JAR_DEPTH {
        return Ok(None);
    }

    let nested_names: Vec<String> = (0..archive.len())
        .filter_map(|i| {
            let entry = archive.by_index(i).ok()?;
            if entry.is_dir() {
                return None;
            }
            let name = entry.name();
            if is_nested_jar_entry(name) {
                Some(name.to_string())
            } else {
                None
            }
        })
        .collect();

    for nested_name in nested_names {
        let Ok(mut entry) = archive.by_name(&nested_name) else {
            continue;
        };
        let mut nested_bytes = Vec::with_capacity(entry.size() as usize);
        if entry.read_to_end(&mut nested_bytes).is_err() {
            continue;
        }
        let Ok(mut nested_archive) = zip::ZipArchive::new(std::io::Cursor::new(nested_bytes)) else {
            continue;
        };
        if let Ok(Some(found)) =
            read_zip_entry_bytes_from_archive(&mut nested_archive, normalized, depth + 1)
        {
            return Ok(Some(found));
        }
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::process::Stdio;
    use tokio::process::Command;

    #[tokio::test]
    async fn cancel_token_wakes_and_kills_child_process() {
        let cancel = JobCancelToken::new();
        let cancel_clone = cancel.clone();

        let child = Command::new("sh")
            .arg("-c")
            .arg("sleep 30")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn sleep child");
        let pid = child.id().expect("child pid");

        let handle = tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = cancel_clone.cancelled() => "cancelled",
                _ = child.wait_with_output() => "completed",
            }
        });

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cancel.cancel();
        let outcome = handle.await.expect("join");
        assert_eq!(outcome, "cancelled");
        assert!(cancel.is_cancelled());

        // Give OS a moment to reap SIGKILL'd child
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let still_running = Command::new("kill")
            .arg("-0")
            .arg(pid.to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(!still_running, "expected child process {pid} to be killed");
    }

    #[test]
    fn infers_source_keys_for_minecraft_and_maven_jobs() {
        let mc_job = JobRecord {
            id: Uuid::new_v4(),
            job_type: "index_minecraft".into(),
            target_label: "minecraft:26.1".into(),
            status: "running".into(),
            progress_pct: 45,
            message: String::new(),
            created_at: Utc::now(),
            started_at: None,
            finished_at: None,
        };
        assert_eq!(
            infer_source_key_from_job(&mc_job),
            Some(("vanilla".into(), "minecraft".into(), "26.1".into()))
        );

        let maven_job = JobRecord {
            job_type: "index_maven".into(),
            target_label: "com.daqem.arc:arc-common:19.0.1".into(),
            ..mc_job
        };
        assert_eq!(
            infer_source_key_from_job(&maven_job),
            Some(("maven".into(), "com.daqem.arc:arc-common".into(), "19.0.1".into()))
        );
    }
}
