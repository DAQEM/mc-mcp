use crate::api::{ApiError, ApiResult, AppState};
use crate::db::{profiles, sources};
use crate::workers::workspace;
use axum::{
    Json,
    extract::{Path, State},
};
use mc_mcp_core::model::WorkspaceSyncPayload;

pub async fn get_manifest(
    State(state): State<AppState>,
    Path(profile_slug): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&profile_slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{profile_slug}' not found")))?;
    let files = sources::get_workspace_manifest(&state.pool, profile.profile.id).await?;
    Ok(Json(serde_json::json!({
        "profile_slug": profile.profile.slug,
        "files": files,
    })))
}

pub async fn sync_workspace(
    State(state): State<AppState>,
    Path(profile_slug): Path<String>,
    Json(payload): Json<WorkspaceSyncPayload>,
) -> ApiResult<Json<serde_json::Value>> {
    let result = workspace::process_workspace_sync(&state.pool, &profile_slug, &payload).await?;
    Ok(Json(
        serde_json::to_value(result).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}
