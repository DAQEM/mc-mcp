use crate::api::{ApiError, ApiResult, AppState};
use crate::db::profiles;
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct CreateProfileBody {
    pub slug: String,
    pub display_name: String,
    pub mc_version: String,
    #[serde(default)]
    pub is_default: bool,
    pub knot_config: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileBody {
    pub display_name: Option<String>,
    pub mc_version: Option<String>,
    pub is_default: Option<bool>,
    pub knot_config: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
pub struct CloneProfileBody {
    pub slug: String,
    pub display_name: String,
    pub mc_version: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default = "default_true")]
    pub include_workspace_sources: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct SourceAttachmentInput {
    pub source_id: i32,
    pub priority: i32,
}

#[derive(Debug, Deserialize)]
pub struct SetProfileSourcesBody {
    pub sources: Vec<SourceAttachmentInput>,
}

pub async fn list_profiles(
    State(state): State<AppState>,
) -> ApiResult<Json<serde_json::Value>> {
    let list = profiles::list_profiles(&state.pool).await?;
    Ok(Json(serde_json::json!({ "profiles": list })))
}

pub async fn get_profile(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<Json<serde_json::Value>> {
    let p = profiles::get_profile_by_slug(&state.pool, &slug)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    Ok(Json(serde_json::to_value(p).map_err(|e| ApiError::internal(e.to_string()))?))
}

pub async fn create_profile(
    State(state): State<AppState>,
    Json(body): Json<CreateProfileBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let slug = body.slug.trim();
    if slug.is_empty()
        || !slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError::bad_request(
            "slug must be non-empty and contain only URL-safe characters (a-z, 0-9, -, _)",
        ));
    }
    if body.display_name.trim().is_empty() || body.mc_version.trim().is_empty() {
        return Err(ApiError::bad_request(
            "display_name and mc_version are required",
        ));
    }
    let created = profiles::create_profile(
        &state.pool,
        slug,
        body.display_name.trim(),
        body.mc_version.trim(),
        body.is_default,
        body.knot_config,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(created).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}

pub async fn update_profile(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(body): Json<UpdateProfileBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let updated = profiles::update_profile(
        &state.pool,
        &slug,
        body.display_name.as_deref(),
        body.mc_version.as_deref(),
        body.is_default,
        body.knot_config,
    )
    .await?
    .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    Ok(Json(
        serde_json::to_value(updated).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn delete_profile(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> ApiResult<StatusCode> {
    let deleted = profiles::delete_profile(&state.pool, &slug).await?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!("profile '{slug}' not found")))
    }
}

pub async fn clone_profile(
    State(state): State<AppState>,
    Path(source_slug): Path<String>,
    Json(body): Json<CloneProfileBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    let new_slug = body.slug.trim();
    if new_slug.is_empty()
        || !new_slug
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(ApiError::bad_request(
            "slug must be non-empty and contain only URL-safe characters (a-z, 0-9, -, _)",
        ));
    }
    if body.display_name.trim().is_empty() {
        return Err(ApiError::bad_request("display_name is required"));
    }
    let cloned = profiles::clone_profile(
        &state.pool,
        &source_slug,
        new_slug,
        body.display_name.trim(),
        body.mc_version.as_deref(),
        body.is_default,
        body.include_workspace_sources,
    )
    .await?
    .ok_or_else(|| ApiError::not_found(format!("profile '{source_slug}' not found")))?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::to_value(cloned).map_err(|e| ApiError::internal(e.to_string()))?),
    ))
}

pub async fn set_profile_sources(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Json(body): Json<SetProfileSourcesBody>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::get_profile_by_slug(&state.pool, &slug)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let pairs: Vec<(i32, i32)> = body
        .sources
        .iter()
        .map(|s| (s.source_id, s.priority))
        .collect();
    let updated = profiles::set_profile_sources(&state.pool, profile.profile.id, &pairs).await?;
    Ok(Json(serde_json::json!({
        "profile_slug": slug,
        "sources": updated,
    })))
}

pub async fn get_client_config(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::get_profile_by_slug(&state.pool, &slug)
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;

    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:8080");
    let base_url = format!("{proto}://{host}");
    let mcp_url = format!("{base_url}/mcp?profile={}", profile.profile.slug);

    let zed = serde_json::json!({
        "context_servers": {
            format!("mc-mcp-{}", profile.profile.slug): {
                "url": mcp_url,
                "headers": {
                    "Authorization": "Bearer ${MC_MCP_TOKEN}"
                }
            }
        }
    });

    let intellij = serde_json::json!({
        "mcpServers": {
            format!("mc-mcp-{}", profile.profile.slug): {
                "type": "http",
                "url": mcp_url,
                "headers": {
                    "Authorization": "Bearer YOUR_MC_MCP_TOKEN"
                }
            }
        }
    });

    let claude_code = serde_json::json!({
        "mcpServers": {
            format!("mc-mcp-{}", profile.profile.slug): {
                "type": "http",
                "url": mcp_url,
                "headers": {
                    "Authorization": "Bearer ${MC_MCP_TOKEN}"
                }
            }
        }
    });

    let t3_code = serde_json::json!({
        "mcpServers": {
            format!("mc-mcp-{}", profile.profile.slug): {
                "url": mcp_url,
                "headers": {
                    "Authorization": "Bearer ${MC_MCP_TOKEN}"
                }
            }
        }
    });

    let watch_cmd = format!(
        "mc-mcp watch --server {base_url} --token \"$MC_MCP_TOKEN\" --profile {} --dir .",
        profile.profile.slug
    );

    Ok(Json(serde_json::json!({
        "profile_slug": profile.profile.slug,
        "mcp_url": mcp_url,
        "t3_code": t3_code,
        "zed": zed,
        "intellij": intellij,
        "claude_code": claude_code,
        "watch_command": watch_cmd,
    })))
}
