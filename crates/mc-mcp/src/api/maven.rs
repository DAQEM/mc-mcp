use crate::api::{ApiError, ApiResult, AppState};
use crate::db::sources;
use crate::workers::maven::{self, MavenIndexRequest};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct CreateRepoBody {
    pub name: String,
    pub base_url: String,
    #[serde(default)]
    pub repository_path: String,
    pub repo_type: String,
    #[serde(default)]
    pub auto_index_groups: Vec<String>,
    pub auth_header: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BrowseQuery {
    pub repo: String,
    #[serde(default)]
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct VersionsQuery {
    pub repo: String,
    pub group: String,
    pub artifact: String,
}

#[derive(Debug, Deserialize)]
pub struct SourcesQuery {
    pub tier: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PatchSourceBody {
    pub enabled: bool,
}

pub async fn list_repositories(
    State(state): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let repos = sources::list_repositories(&state.pool).await?;
    Ok(Json(serde_json::json!({ "repositories": repos })))
}

pub async fn create_repository(
    State(state): State<AppState>,
    Json(body): Json<CreateRepoBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if body.name.trim().is_empty() || body.base_url.trim().is_empty() {
        return Err(ApiError::bad_request("name and base_url are required"));
    }
    if !matches!(body.repo_type.as_str(), "reposilite" | "standard") {
        return Err(ApiError::bad_request(
            "repo_type must be 'reposilite' or 'standard'",
        ));
    }
    let groups = serde_json::to_value(&body.auto_index_groups)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let created = sources::create_repository(
        &state.pool,
        body.name.trim(),
        body.base_url.trim(),
        body.repository_path.trim(),
        &body.repo_type,
        &groups,
        body.auth_header.as_deref(),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(created).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}

pub async fn delete_repository(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> ApiResult<StatusCode> {
    let deleted = sources::delete_repository(&state.pool, id).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("repository {id} not found")))
    }
}

pub async fn browse_maven(
    State(state): State<AppState>,
    Query(q): Query<BrowseQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let repo = sources::get_repository_by_name(&state.pool, &q.repo)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repository '{}' not found", q.repo)))?;
    let res = maven::browse_repository(&state.worker.http, &repo, &q.path).await?;
    Ok(Json(
        serde_json::to_value(res).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn list_maven_versions(
    State(state): State<AppState>,
    Query(q): Query<VersionsQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let repo = sources::get_repository_by_name(&state.pool, &q.repo)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("repository '{}' not found", q.repo)))?;
    let res =
        maven::list_artifact_versions(&state.worker.http, &repo, &q.group, &q.artifact).await?;
    Ok(Json(
        serde_json::to_value(res).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn load_maven_artifact(
    State(state): State<AppState>,
    Json(body): Json<MavenIndexRequest>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if body.repository_name.trim().is_empty()
        || body.group_id.trim().is_empty()
        || body.artifact_id.trim().is_empty()
    {
        return Err(ApiError::bad_request(
            "repository_name, group_id, and artifact_id are required",
        ));
    }
    let job = state.worker.enqueue_maven_index(body).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(job).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}

pub async fn list_sources(
    State(state): State<AppState>,
    Query(q): Query<SourcesQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let list = sources::list_sources(&state.pool, q.tier.as_deref()).await?;
    Ok(Json(serde_json::json!({ "sources": list })))
}

pub async fn patch_source(
    State(state): State<AppState>,
    Path(id): Path<i32>,
    Json(body): Json<PatchSourceBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let updated = sources::set_source_enabled(&state.pool, id, body.enabled)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("source {id} not found")))?;
    Ok(Json(
        serde_json::to_value(updated).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn delete_source(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> ApiResult<StatusCode> {
    let deleted = sources::delete_source(&state.pool, id)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("source {id} not found")))?;

    // Best-effort cleanup of cached JAR files on disk
    for path_opt in [deleted.sources_jar_path, deleted.binary_jar_path] {
        if let Some(p) = path_opt {
            let _ = tokio::fs::remove_file(p).await;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}
