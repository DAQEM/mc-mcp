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

pub async fn create_job(
    pool: &PgPool,
    bus: &JobEventBus,
    job_type: &str,
    target_label: &str,
    message: &str,
) -> Result<JobRecord> {
    let id = Uuid::new_v4();
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        INSERT INTO jobs (id, job_type, target_label, status, progress_pct, message)
        VALUES ($1, $2, $3, 'queued', 0, $4)
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(job_type)
    .bind(target_label)
    .bind(message)
    .fetch_one(pool)
    .await?;
    let rec: JobRecord = row.into();
    bus.publish(rec.clone());
    Ok(rec)
}

pub async fn update_job_progress(
    pool: &PgPool,
    bus: &JobEventBus,
    id: Uuid,
    status: &str,
    progress_pct: i16,
    message: &str,
) -> Result<JobRecord> {
    let row = sqlx::query_as::<_, JobRow>(
        r#"
        UPDATE jobs
        SET status = $2,
            progress_pct = $3,
            message = $4,
            started_at = CASE WHEN $2 = 'running' AND started_at IS NULL THEN NOW() ELSE started_at END,
            finished_at = CASE WHEN $2 IN ('succeeded', 'failed') THEN NOW() ELSE finished_at END
        WHERE id = $1
        RETURNING id, job_type, target_label, status, progress_pct, message, created_at, started_at, finished_at
        "#,
    )
    .bind(id)
    .bind(status)
    .bind(progress_pct)
    .bind(message)
    .fetch_one(pool)
    .await?;
    let rec: JobRecord = row.into();
    bus.publish(rec.clone());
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
