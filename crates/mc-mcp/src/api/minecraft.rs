use crate::api::{ApiError, ApiResult, AppState};
use crate::db::sources;
use crate::workers::minecraft;
use axum::{
    Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Deserialize)]
pub struct ManifestQuery {
    #[serde(default)]
    pub include_snapshots: bool,
}

#[derive(Debug, Deserialize)]
pub struct IndexMinecraftBody {
    pub version: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Serialize)]
pub struct AnnotatedMinecraftVersion {
    pub id: String,
    pub version_type: String,
    pub release_time: String,
    pub indexed: bool,
    pub status: String,
    pub source_id: Option<i32>,
    pub symbol_count: i32,
    pub error_message: Option<String>,
}

pub async fn get_manifest(
    State(state): State<AppState>,
    Query(q): Query<ManifestQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let manifest =
        minecraft::fetch_mojang_manifest(&state.worker.http, &state.worker.data_dir).await?;
    let vanilla_sources = sources::list_sources(&state.pool, Some("vanilla")).await?;
    let by_ver: HashMap<String, _> = vanilla_sources
        .into_iter()
        .filter(|s| s.origin == "minecraft")
        .map(|s| (s.version.clone(), s))
        .collect();

    let versions: Vec<AnnotatedMinecraftVersion> = manifest
        .versions
        .into_iter()
        .filter(|v| {
            // Focus on Minecraft 26.x unobfuscated versions (plus any already-indexed versions)
            let is_26 = v.id.starts_with("26.");
            let type_ok = q.include_snapshots || v.version_type == "release";
            (is_26 && type_ok) || by_ver.contains_key(&v.id)
        })
        .map(|v| {
            if let Some(src) = by_ver.get(&v.id) {
                AnnotatedMinecraftVersion {
                    id: v.id,
                    version_type: v.version_type,
                    release_time: v.release_time,
                    indexed: src.status == "ready",
                    status: src.status.clone(),
                    source_id: Some(src.id),
                    symbol_count: src.symbol_count,
                    error_message: src.error_message.clone(),
                }
            } else {
                AnnotatedMinecraftVersion {
                    id: v.id,
                    version_type: v.version_type,
                    release_time: v.release_time,
                    indexed: false,
                    status: "not_loaded".to_string(),
                    source_id: None,
                    symbol_count: 0,
                    error_message: None,
                }
            }
        })
        .collect();

    Ok(Json(serde_json::json!({
        "latest": manifest.latest,
        "versions": versions,
    })))
}

pub async fn enqueue_index(
    State(state): State<AppState>,
    Json(body): Json<IndexMinecraftBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let ver = body.version.trim();
    if ver.is_empty() {
        return Err(ApiError::bad_request("version is required"));
    }
    let job = state
        .worker
        .enqueue_minecraft_index(ver.to_string(), body.force)
        .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::to_value(job).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}

pub async fn delete_version(
    State(state): State<AppState>,
    Path(version): Path<String>,
) -> ApiResult<StatusCode> {
    if let Some(src) = sources::get_source_by_key(&state.pool, "vanilla", "minecraft", &version).await? {
        sources::delete_source(&state.pool, src.id).await?;
    }
    let ver_dir = state
        .worker
        .data_dir
        .join("cache")
        .join("minecraft")
        .join(&version);
    if ver_dir.exists() {
        let _ = tokio::fs::remove_dir_all(&ver_dir).await;
    }
    Ok(StatusCode::NO_CONTENT)
}
