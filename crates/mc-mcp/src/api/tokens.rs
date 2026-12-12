use crate::api::{ApiError, ApiResult, AppState};
use crate::db::tokens;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct CreateTokenBody {
    pub name: String,
    #[serde(default = "default_scopes")]
    pub scopes: Vec<String>,
}

fn default_scopes() -> Vec<String> {
    vec!["mcp".into(), "api".into(), "sync".into()]
}

pub async fn list_tokens(State(state): State<AppState>) -> ApiResult<Json<serde_json::Value>> {
    let list = tokens::list_tokens(&state.pool).await?;
    Ok(Json(serde_json::json!({ "tokens": list })))
}

pub async fn create_token(
    State(state): State<AppState>,
    Json(body): Json<CreateTokenBody>,
) -> ApiResult<(StatusCode, Json<serde_json::Value>)> {
    if body.name.trim().is_empty() {
        return Err(ApiError::bad_request("token name is required"));
    }
    let valid_scopes: Vec<String> = body
        .scopes
        .into_iter()
        .filter(|s| matches!(s.as_str(), "mcp" | "api" | "sync"))
        .collect();
    if valid_scopes.is_empty() {
        return Err(ApiError::bad_request(
            "at least one valid scope ('mcp', 'api', 'sync') is required",
        ));
    }
    let (record, secret) = tokens::create_token(&state.pool, body.name.trim(), &valid_scopes).await?;
    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "token": record,
            "secret": secret,
        })),
    ))
}

pub async fn revoke_token(
    State(state): State<AppState>,
    Path(id): Path<i32>,
) -> ApiResult<StatusCode> {
    let revoked = tokens::revoke_token(&state.pool, id).await?;
    if revoked {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found(format!(
            "active token {id} not found"
        )))
    }
}
