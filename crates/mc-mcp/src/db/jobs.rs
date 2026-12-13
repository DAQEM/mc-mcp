use anyhow::Result;
use chrono::{DateTime, Utc};
use mc_mcp_core::model::JobRecord;
use sqlx::{FromRow, PgPool};
use tokio::sync::broadcast;
use uuid::Uuid;

#[derive(Clone)]
pub struct JobEventBus {
    tx: broadcast::Sender<JobRecord>,
}

impl JobEventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self { tx }
    }

    pub fn publish(&self, job: JobRecord) {
        let _ = self.tx.send(job);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<JobRecord> {
        self.tx.subscribe()
    }
}

#[derive(Debug, Clone)]
pub struct JobWithPayload {
    pub job: JobRecord,
    pub payload: serde_json::Value,
}

#[derive(Debug, FromRow)]
struct JobRow {
    id: Uuid,
    job_type: String,
    target_label: String,
    status: String,
    progress_pct: i16,
    message: String,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, FromRow)]
struct JobPayloadRow {
    id: Uuid,
    job_type: String,
    target_label: String,
    status: String,
    progress_pct: i16,
    message: String,
    payload: serde_json::Value,
    created_at: DateTime<Utc>,
    started_at: Option<DateTime<Utc>>,
    finished_at: Option<DateTime<Utc>>,
}

impl From<JobRow> for JobRecord {
    fn from(r: JobRow) -> Self {
        Self {
            id: r.id,
            job_type: r.job_type,
            target_label: r.target_label,
            status: r.status,
            progress_pct: r.progress_pct,
            message: r.message,
            created_at: r.created_at,
            started_at: r.started_at,
            finished_at: r.finished_at,
        }
    }
}

impl From<JobPayloadRow> for JobWithPayload {
    fn from(r: JobPayloadRow) -> Self {
        Self {
            job: JobRecord {
                id: r.id,
                job_type: r.job_type,
                target_label: r.target_label,
                status: r.status,
                progress_pct: r.progress_pct,
                message: r.message,
                created_at: r.created_at,
                started_at: r.started_at,
                finished_at: r.finished_at,
            },
            payload: r.payload,
        }
    }
}

pub async fn create_job(
    pool: &PgPool,
    bus: &JobEventBus,
    job_type: &str,
    target_label: &str,
    message: &str,
) -> Result<JobRecord> {
    create_job_with_payload(
        pool,
        bus,
        job_type,
        target_label,
        message,
        &serde_json::json!({}),
    )
    .await
}

pub async fn create_job_with_payload(
    pool: &PgPool,
    bus: &JobEventBus,
    job_type: &str,
    target_label: &str,
    message: &str,
    payload: &serde_json::Value,
) -> Result<JobRecord> {
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        INSERT INTO jobs (id, job_type, target_label, status, progress_pct, message, payload)
        VALUES ($1, $2, $3, 'queued', 0, $4, $5)
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(job_type)
    .bind(target_label)
    .bind(message)
    .bind(payload)
    .fetch_one(pool)
    .await?;
    let rec: JobRecord = row.into();
    bus.publish(rec.clone());
    Ok(rec)
}

/// Updates job status/progress unless the job has already been cancelled (to prevent in-flight
/// tasks from overwriting a `cancelled` state during abort).
pub async fn update_job_progress(
    pool: &PgPool,
    bus: &JobEventBus,
    id: Uuid,
    status: &str,
    progress_pct: i16,
    message: &str,
) -> Result<Option<JobRecord>> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        UPDATE jobs
        SET status = $2,
            progress_pct = $3,
            message = $4,
            started_at = CASE WHEN $2 = 'running' AND started_at IS NULL THEN NOW() ELSE started_at END,
            finished_at = CASE WHEN $2 IN ('succeeded', 'failed', 'cancelled') THEN NOW() ELSE finished_at END
        WHERE id = $1
          AND (status <> 'cancelled' OR $2 = 'cancelled')
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(status)
    .bind(progress_pct)
    .bind(message)
    .fetch_optional(pool)
    .await?;
    let rec: Option<JobRecord> = row.map(Into::into);
    if let Some(ref r) = rec {
        bus.publish(r.clone());
    }
    Ok(rec)
}

pub async fn mark_job_cancelled(
    pool: &PgPool,
    bus: &JobEventBus,
    id: Uuid,
    message: &str,
) -> Result<Option<JobRecord>> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        UPDATE jobs
        SET status = 'cancelled',
            message = $2,
            finished_at = NOW()
        WHERE id = $1 AND status IN ('queued', 'running')
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(message)
    .fetch_optional(pool)
    .await?;
    let rec: Option<JobRecord> = row.map(Into::into);
    if let Some(ref r) = rec {
        bus.publish(r.clone());
    }
    Ok(rec)
}

pub async fn requeue_job_for_resume(
    pool: &PgPool,
    bus: &JobEventBus,
    id: Uuid,
    message: &str,
) -> Result<Option<JobRecord>> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        UPDATE jobs
        SET status = 'queued',
            progress_pct = 0,
            message = $2,
            finished_at = NULL
        WHERE id = $1 AND status IN ('queued', 'running')
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(message)
    .fetch_optional(pool)
    .await?;
    let rec: Option<JobRecord> = row.map(Into::into);
    if let Some(ref r) = rec {
        bus.publish(r.clone());
    }
    Ok(rec)
}

pub async fn list_recent_jobs(pool: &PgPool, limit: i64) -> Result<Vec<JobRecord>> {
    let rows = sqlx::query_as::<_, JobRow>(
        r#"
        SELECT id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        FROM jobs
        ORDER BY created_at DESC
        LIMIT $1
        "#,
    )
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn list_incomplete_jobs(pool: &PgPool) -> Result<Vec<JobWithPayload>> {
    let rows = sqlx::query_as::<_, JobPayloadRow>(
        r#"
        SELECT id, job_type, target_label, status, progress_pct, message, payload, created_at, started_at, finished_at
        FROM jobs
        WHERE status IN ('queued', 'running')
        ORDER BY created_at ASC
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn get_job(pool: &PgPool, id: Uuid) -> Result<Option<JobRecord>> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        SELECT id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        FROM jobs
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn get_job_with_payload(pool: &PgPool, id: Uuid) -> Result<Option<JobWithPayload>> {
    let row = sqlx::query_as::<_, JobPayloadRow>(
        r#"
        SELECT id, job_type, target_label, status, progress_pct, message, payload, created_at, started_at, finished_at
        FROM jobs
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

/// Atomically claims the oldest queued job matching `job_types` for a remote worker.
pub async fn claim_next_queued_job(
    pool: &PgPool,
    bus: &JobEventBus,
    worker_id: &str,
    job_types: &[String],
) -> Result<Option<JobWithPayload>> {
    if job_types.is_empty() {
        return Ok(None);
    }
    let msg = format!("Claimed by remote worker '{worker_id}'");
    let row = sqlx::query_as::<_, JobPayloadRow>(
        r#"
        WITH next_job AS (
            SELECT id
            FROM jobs
            WHERE status = 'queued'
              AND job_type = ANY($1)
            ORDER BY created_at ASC
            LIMIT 1
            FOR UPDATE SKIP LOCKED
        )
        UPDATE jobs j
        SET status = 'running',
            progress_pct = GREATEST(j.progress_pct, 2),
            message = $2,
            started_at = COALESCE(j.started_at, NOW()),
            finished_at = NULL
        FROM next_job
        WHERE j.id = next_job.id
        RETURNING j.id, j.job_type, j.target_label, j.status, j.progress_pct, j.message, j.payload, j.created_at, j.started_at, j.finished_at
        "#,
    )
    .bind(job_types)
    .bind(&msg)
    .fetch_optional(pool)
    .await?;

    let claimed = row.map(JobWithPayload::from);
    if let Some(ref item) = claimed {
        bus.publish(item.job.clone());
    }
    Ok(claimed)
}

/// Releases a running job back to `queued` (e.g. when a remote worker shuts down gracefully).
pub async fn release_job_to_queue(
    pool: &PgPool,
    bus: &JobEventBus,
    id: Uuid,
    message: &str,
) -> Result<Option<JobRecord>> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        UPDATE jobs
        SET status = 'queued',
            progress_pct = 0,
            message = $2,
            finished_at = NULL
        WHERE id = $1 AND status = 'running'
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(message)
    .fetch_optional(pool)
    .await?;
    let rec: Option<JobRecord> = row.map(Into::into);
    if let Some(ref r) = rec {
        bus.publish(r.clone());
    }
    Ok(rec)
}
