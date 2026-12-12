use crate::api::{ApiError, ApiResult, AppState};
use crate::db::{profiles, search};
use crate::engine::{self, diff, knot, validate};
use axum::{
    Json,
    extract::{Path, Query, State},
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: String,
    pub tier: Option<String>,
    pub origin: Option<String>,
    pub kind: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct SourceQuery {
    pub fqcn: String,
    pub member: Option<String>,
    pub source_origin: Option<String>,
    pub start_line: Option<u32>,
    pub end_line: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct BytecodeQuery {
    pub fqcn: String,
    pub source_origin: Option<String>,
    #[serde(default)]
    pub include_inherited: bool,
}

#[derive(Debug, Deserialize)]
pub struct ValidateQuery {
    pub loader: Option<String>,
    pub origin: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct KnotQuery {
    pub service_fqcn: Option<String>,
    pub loader: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DiffQuery {
    pub origin: String,
    pub from: String,
    pub to: String,
    pub package_filter: Option<String>,
    pub check_profile_impact: Option<bool>,
}

pub async fn search_symbols(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let hits = search::search_symbols(
        &state.pool,
        profile.profile.id,
        &q.q,
        q.tier.as_deref(),
        q.origin.as_deref(),
        q.kind.as_deref(),
        q.limit.unwrap_or(30),
    )
    .await?;
    Ok(Json(serde_json::json!({
        "profile": profile.profile.slug,
        "results": hits,
    })))
}

pub async fn get_source(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<SourceQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let res = engine::load_class_source_code(
        &state.pool,
        profile.profile.id,
        &q.fqcn,
        q.member.as_deref(),
        q.source_origin.as_deref(),
        q.start_line,
        q.end_line,
    )
    .await
    .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    Ok(Json(
        serde_json::to_value(res).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn get_bytecode(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<BytecodeQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let info = engine::load_class_bytecode(
        &state.pool,
        profile.profile.id,
        &q.fqcn,
        q.source_origin.as_deref(),
        q.include_inherited,
    )
    .await
    .map_err(|e| ApiError::not_found(format!("{e:#}")))?;
    Ok(Json(
        serde_json::to_value(info).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn validate_hooks(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<ValidateQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let report = validate::validate_profile_hooks(
        &state.pool,
        profile.profile.id,
        &profile.profile.slug,
        q.loader.as_deref(),
        q.origin.as_deref(),
    )
    .await?;
    Ok(Json(
        serde_json::to_value(report).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn resolve_knot(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<KnotQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let report = knot::resolve_knot_modules(
        &state.pool,
        profile.profile.id,
        &profile.profile.slug,
        &profile.profile.knot_config,
        q.service_fqcn.as_deref(),
        q.loader.as_deref(),
    )
    .await?;
    Ok(Json(
        serde_json::to_value(report).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}

pub async fn diff_versions(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<DiffQuery>,
) -> ApiResult<Json<serde_json::Value>> {
    let profile = profiles::resolve_profile(&state.pool, Some(&slug))
        .await?
        .ok_or_else(|| ApiError::not_found(format!("profile '{slug}' not found")))?;
    let report = diff::diff_source_versions(
        &state.pool,
        Some(profile.profile.id),
        &q.origin,
        &q.from,
        &q.to,
        q.package_filter.as_deref(),
        q.check_profile_impact.unwrap_or(true),
    )
    .await?;
    Ok(Json(
        serde_json::to_value(report).map_err(|e| ApiError::internal(e.to_string()))?,
    ))
}
