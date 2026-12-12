pub mod maven;
pub mod minecraft;
pub mod workspace;

use crate::db::jobs::{self, JobEventBus};
use anyhow::{Context, Result};
use mc_mcp_core::model::JobRecord;
use sqlx::PgPool;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct WorkerPool {
    pub pool: PgPool,
    pub http: reqwest::Client,
    pub bus: JobEventBus,
    pub data_dir: PathBuf,
    pub vineflower_xmx: String,
    pub job_semaphore: Arc<Semaphore>,
    pub vineflower_semaphore: Arc<Semaphore>,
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
            job_semaphore: Arc::new(Semaphore::new(max_concurrent_jobs.max(1))),
            vineflower_semaphore: Arc::new(Semaphore::new(1)),
        })
    }

    pub async fn enqueue_minecraft_index(
        &self,
        version: String,
        force: bool,
    ) -> Result<JobRecord> {
        let label = format!("minecraft:{version}");
        let job = jobs::create_job(
            &self.pool,
            &self.bus,
            "index_minecraft",
            &label,
            &format!("Queued Minecraft {version} indexing"),
        )
        .await?;

        let worker = self.clone();
        let job_id = job.id;
        tokio::spawn(async move {
            let Ok(_permit) = worker.job_semaphore.clone().acquire_owned().await else {
                return;
            };
            if let Err(err) =
                minecraft::run_minecraft_index(&worker, job_id, &version, force).await
            {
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

        Ok(job)
    }

    pub async fn enqueue_maven_index(
        &self,
        req: maven::MavenIndexRequest,
    ) -> Result<JobRecord> {
        let ver_display = req.version.as_deref().unwrap_or("latest");
        let label = format!("{}:{}:{}", req.group_id, req.artifact_id, ver_display);
        let job = jobs::create_job(
            &self.pool,
            &self.bus,
            "index_maven",
            &label,
            &format!("Queued Maven indexing for {label}"),
        )
        .await?;

        let worker = self.clone();
        let job_id = job.id;
        tokio::spawn(async move {
            let Ok(_permit) = worker.job_semaphore.clone().acquire_owned().await else {
                return;
            };
            if let Err(err) = maven::run_maven_index(&worker, job_id, &req).await {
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

        Ok(job)
    }
}

/// Read a UTF-8 text entry from a ZIP/JAR file on disk.
pub fn read_zip_entry_string(jar_path: &Path, entry_path: &str) -> Result<Option<String>> {
    let file = std::fs::File::open(jar_path)
        .with_context(|| format!("failed to open archive {}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("failed to read zip archive {}", jar_path.display()))?;

    let normalized = entry_path.trim_start_matches('/');
    match archive.by_name(normalized) {
        Ok(mut entry) => {
            let mut s = String::new();
            entry.read_to_string(&mut s)?;
            Ok(Some(s))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Read raw bytes of an entry from a ZIP/JAR file on disk.
pub fn read_zip_entry_bytes(jar_path: &Path, entry_path: &str) -> Result<Option<Vec<u8>>> {
    let file = std::fs::File::open(jar_path)
        .with_context(|| format!("failed to open archive {}", jar_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("failed to read zip archive {}", jar_path.display()))?;

    let normalized = entry_path.trim_start_matches('/');
    match archive.by_name(normalized) {
        Ok(mut entry) => {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf)?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
