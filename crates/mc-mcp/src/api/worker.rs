use crate::api::{ApiError, ApiResult, AppState};
use crate::db::{jobs, profiles, sources};
use crate::workers::maven::MavenIndexRequest;
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::StatusCode,
};
use futures::StreamExt;
use mc_mcp_core::model::{
    ExtractedHook, ExtractedResource, ExtractedSymbol, JobRecord, PRIORITY_MAVEN,
    RepositoryRecord, SourceRecord,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct ClaimJobBody {
    pub worker_id: String,
    #[serde(default = "default_job_types")]
    pub job_types: Vec<String>,
}

fn default_job_types() -> Vec<String> {
    vec!["index_minecraft".into(), "index_maven".into()]
}

/// Serializable repository details (including optional `auth_header`) sent exclusively to
/// authenticated remote workers so they can fetch private Maven artifacts.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerRepositoryInfo {
    pub id: i32,
    pub name: String,
    pub base_url: String,
    pub repository_path: String,
    pub repo_type: String,
    pub auth_header: Option<String>,
}

impl From<RepositoryRecord> for WorkerRepositoryInfo {
    fn from(r: RepositoryRecord) -> Self {
        Self {
            id: r.id,
            name: r.name,
            base_url: r.base_url,
            repository_path: r.repository_path,
            repo_type: r.repo_type,
            auth_header: r.auth_header,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimedJobResponse {
    pub job: JobRecord,
    pub payload: serde_json::Value,
    pub existing_source: Option<SourceRecord>,
    pub repository: Option<WorkerRepositoryInfo>,
}

#[derive(Debug, Deserialize)]
pub struct HeartbeatBody {
    pub progress_pct: i16,
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct PrepareSourceBody {
    pub tier: String,
    pub origin: String,
    pub version: String,
    pub repository_id: Option<i32>,
}

#[derive(Debug, Deserialize)]
pub struct ArtifactUploadQuery {
    pub source_id: i32,
    pub kind: String,
}

#[derive(Debug, Deserialize)]
pub struct IngestBatchBody {
    pub source_id: i32,
    #[serde(default)]
    pub reset: bool,
    #[serde(default)]
    pub symbols: Vec<ExtractedSymbol>,
    #[serde(default)]
    pub hooks: Vec<ExtractedHook>,
    #[serde(default)]
    pub resources: Vec<ExtractedResource>,
}

#[derive(Debug, Deserialize)]
pub struct CompleteJobBody {
    pub source_id: i32,
    pub sha256: String,
    pub sources_jar_path: Option<String>,
    pub binary_jar_path: Option<String>,
    pub symbol_count: i32,
    #[serde(default)]
    pub profile_slugs: Vec<String>,
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct FailJobBody {
    pub source_id: Option<i32>,
    pub error: String,
}

#[derive(Debug, Deserialize)]
pub struct ReleaseJobBody {
    pub source_id: Option<i32>,
    pub message: Option<String>,
}

pub async fn claim_job(
    State(state): State<AppState>,
    Json(body): Json<ClaimJobBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let worker_id = body.worker_id.trim();
    if worker_id.is_empty() {
        return Err(ApiError::bad_request("worker_id is required"));
    }

    let Some(claimed) =
        jobs::claim_next_queued_job(&state.pool, &state.bus, worker_id, &body.job_types).await?
    else {
        return Ok(Json(serde_json::json!({ "claimed": null })));
    };

    let mut existing_source: Option<SourceRecord> = None;
    let mut repository: Option<WorkerRepositoryInfo> = None;

    match claimed.job.job_type.as_str() {
        "index_minecraft" => {
            let version = claimed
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
                });
            if let Some(ver) = version {
                existing_source =
                    sources::get_source_by_key(&state.pool, "vanilla", "minecraft", &ver).await?;
            }
        }
        "index_maven" => {
            if let Ok(req) = serde_json::from_value::<MavenIndexRequest>(claimed.payload.clone()) {
                if let Some(repo) =
                    sources::get_repository_by_name(&state.pool, &req.repository_name).await?
                {
                    repository = Some(repo.into());
                }
                if let Some(ref ver) = req.version {
                    let origin = format!("{}:{}", req.group_id.trim(), req.artifact_id.trim());
                    existing_source =
                        sources::get_source_by_key(&state.pool, "maven", &origin, ver.trim())
                            .await?;
                }
            }
        }
        _ => {}
    }

    let resp = ClaimedJobResponse {
        job: claimed.job,
        payload: claimed.payload,
        existing_source,
        repository,
    };

    Ok(Json(serde_json::json!({ "claimed": resp })))
}

pub async fn heartbeat_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<HeartbeatBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let Some(current) = jobs::get_job(&state.pool, id).await? else {
        return Err(ApiError::not_found(format!("job {id} not found")));
    };
    if current.status == "cancelled" {
        return Ok(Json(serde_json::json!({
            "cancelled": true,
            "status": current.status,
        })));
    }
    if current.status != "running" {
        return Ok(Json(serde_json::json!({
            "cancelled": true,
            "status": current.status,
        })));
    }

    let pct = body.progress_pct.clamp(0, 99);
    let updated =
        jobs::update_job_progress(&state.pool, &state.bus, id, "running", pct, &body.message)
            .await?;

    Ok(Json(serde_json::json!({
        "cancelled": updated.is_none(),
        "status": updated.map(|u| u.status).unwrap_or_else(|| "cancelled".to_string()),
    })))
}

pub async fn prepare_source(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<PrepareSourceBody>,
) -> ApiResult<Json<serde_json::Value>> {
    ensure_job_running(&state, id).await?;

    if !matches!(body.tier.as_str(), "vanilla" | "maven") {
        return Err(ApiError::bad_request("tier must be 'vanilla' or 'maven'"));
    }

    let existing =
        sources::get_source_by_key(&state.pool, &body.tier, &body.origin, &body.version).await?;
    let source = sources::upsert_source(
        &state.pool,
        &body.tier,
        &body.origin,
        &body.version,
        body.repository_id,
        "indexing",
    )
    .await?;

    Ok(Json(serde_json::json!({
        "source": source,
        "existing": existing,
    })))
}

pub async fn upload_artifact(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<ArtifactUploadQuery>,
    body: Body,
) -> ApiResult<Json<serde_json::Value>> {
    ensure_job_running(&state, id).await?;

    let source = sources::get_source_by_id(&state.pool, q.source_id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("source {} not found", q.source_id)))?;

    let dest = resolve_artifact_dest(&state, &source, &q.kind).await?;
    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| ApiError::internal(format!("failed to create cache dir: {e}")))?;
    }

    let tmp_path = dest.with_extension("jar.part");
    let mut file = tokio::fs::File::create(&tmp_path)
        .await
        .map_err(|e| ApiError::internal(format!("failed to create temp artifact file: {e}")))?;

    let mut stream = body.into_data_stream();
    let mut total_bytes = 0u64;
    while let Some(chunk_res) = stream.next().await {
        let chunk = match chunk_res {
            Ok(c) => c,
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(ApiError::bad_request(format!(
                    "error reading upload stream: {e}"
                )));
            }
        };
        if let Err(e) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Err(ApiError::internal(format!(
                "failed writing artifact chunk: {e}"
            )));
        }
        total_bytes += chunk.len() as u64;
    }

    if let Err(e) = file.flush().await {
        drop(file);
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(ApiError::internal(format!("failed flushing artifact: {e}")));
    }
    drop(file);

    tokio::fs::rename(&tmp_path, &dest)
        .await
        .map_err(|e| ApiError::internal(format!("failed finalizing artifact file: {e}")))?;

    Ok(Json(serde_json::json!({
        "path": dest.to_string_lossy(),
        "bytes": total_bytes,
    })))
}

pub async fn ingest_batch(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<IngestBatchBody>,
) -> ApiResult<Json<serde_json::Value>> {
    ensure_job_running(&state, id).await?;

    sources::ingest_source_batch(
        &state.pool,
        body.source_id,
        body.reset,
        &body.symbols,
        &body.hooks,
        &body.resources,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "inserted_symbols": body.symbols.len(),
        "inserted_hooks": body.hooks.len(),
        "inserted_resources": body.resources.len(),
    })))
}

pub async fn complete_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<CompleteJobBody>,
) -> ApiResult<Json<serde_json::Value>> {
    ensure_job_running(&state, id).await?;

    let ready = sources::mark_source_ready(
        &state.pool,
        body.source_id,
        &body.sha256,
        body.sources_jar_path.as_deref(),
        body.binary_jar_path.as_deref(),
        body.symbol_count,
    )
    .await?;

    for slug in &body.profile_slugs {
        if let Some(p) = profiles::resolve_profile(&state.pool, Some(slug)).await? {
            profiles::attach_source_to_profile(
                &state.pool,
                p.profile.id,
                ready.id,
                PRIORITY_MAVEN,
            )
            .await?;
        }
    }

    let job = jobs::update_job_progress(
        &state.pool,
        &state.bus,
        id,
        "succeeded",
        100,
        &body.message,
    )
    .await?;

    Ok(Json(serde_json::json!({
        "job": job,
        "source": ready,
    })))
}

pub async fn fail_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<FailJobBody>,
) -> ApiResult<Json<serde_json::Value>> {
    if let Some(source_id) = body.source_id {
        let _ = sources::mark_source_failed(&state.pool, source_id, &body.error).await;
    }
    let job = jobs::update_job_progress(
        &state.pool,
        &state.bus,
        id,
        "failed",
        100,
        &format!("Failed: {}", body.error),
    )
    .await?;

    Ok(Json(serde_json::json!({ "job": job })))
}

pub async fn release_job(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Option<Json<ReleaseJobBody>>,
) -> ApiResult<Json<serde_json::Value>> {
    let (source_id, msg) = match body {
        Some(Json(b)) => (
            b.source_id,
            b.message.unwrap_or_else(|| {
                "Re-queued after remote worker disconnected (waiting for remote worker)".to_string()
            }),
        ),
        None => (
            None,
            "Re-queued after remote worker disconnected (waiting for remote worker)".to_string(),
        ),
    };

    if let Some(sid) = source_id {
        let _ = sqlx::query(
            "UPDATE sources SET status = 'pending', error_message = NULL WHERE id = $1 AND status = 'indexing'",
        )
        .bind(sid)
        .execute(&state.pool)
        .await;
    }

    let job = jobs::release_job_to_queue(&state.pool, &state.bus, id, &msg).await?;
    Ok(Json(serde_json::json!({ "job": job })))
}

async fn ensure_job_running(state: &AppState, id: Uuid) -> ApiResult<()> {
    let Some(job) = jobs::get_job(&state.pool, id).await? else {
        return Err(ApiError::not_found(format!("job {id} not found")));
    };
    if job.status != "running" {
        return Err(ApiError::conflict(format!(
            "job {id} is {} (no longer running)",
            job.status
        )));
    }
    Ok(())
}

async fn resolve_artifact_dest(
    state: &AppState,
    source: &SourceRecord,
    kind: &str,
) -> ApiResult<PathBuf> {
    let cache_root = state.worker.data_dir.join("cache");
    match source.tier.as_str() {
        "vanilla" => {
            let ver = sanitize_segment(&source.version)?;
            let dir = cache_root.join("minecraft").join(ver);
            match kind {
                "client" | "binary" => Ok(dir.join("client.jar")),
                "sources" => Ok(dir.join("client-sources.jar")),
                other => Err(ApiError::bad_request(format!(
                    "invalid vanilla artifact kind '{other}' (expected 'client' or 'sources')"
                ))),
            }
        }
        "maven" => {
            let (group, artifact) = source
                .origin
                .split_once(':')
                .ok_or_else(|| ApiError::bad_request("invalid maven source origin"))?;
            let repo_name = if let Some(repo_id) = source.repository_id {
                sources::list_repositories(&state.pool)
                    .await?
                    .into_iter()
                    .find(|r| r.id == repo_id)
                    .map(|r| r.name)
                    .unwrap_or_else(|| "remote".to_string())
            } else {
                "remote".to_string()
            };
            let mut dir = cache_root.join("maven").join(sanitize_segment(&repo_name)?);
            for seg in group.split('.') {
                dir = dir.join(sanitize_segment(seg)?);
            }
            let art_clean = sanitize_segment(artifact)?;
            let ver_clean = sanitize_segment(&source.version)?;
            dir = dir.join(&art_clean).join(&ver_clean);
            match kind {
                "sources" => Ok(dir.join(format!("{art_clean}-{ver_clean}-sources.jar"))),
                "binary" => Ok(dir.join(format!("{art_clean}-{ver_clean}.jar"))),
                other => Err(ApiError::bad_request(format!(
                    "invalid maven artifact kind '{other}' (expected 'sources' or 'binary')"
                ))),
            }
        }
        other => Err(ApiError::bad_request(format!(
            "unsupported source tier '{other}' for artifact upload"
        ))),
    }
}

fn sanitize_segment(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(ApiError::bad_request(format!(
            "invalid path segment '{raw}'"
        )));
    }
    Ok(trimmed.to_string())
}

#[allow(dead_code)]
fn _status_check(_: StatusCode) {}
