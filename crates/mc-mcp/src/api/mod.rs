pub mod auth;
pub mod explorer;
pub mod jobs;
pub mod maven;
pub mod minecraft;
pub mod profiles;
pub mod tokens;
pub mod worker;
pub mod workspace;

use crate::auth::{self as auth_mw, AuthState};
use crate::db::jobs::JobEventBus;
use crate::workers::WorkerPool;
use axum::{
    Json, Router,
    extract::DefaultBodyLimit,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware,
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use rust_embed::Embed;
use sqlx::PgPool;
use std::sync::Arc;
use tower_http::limit::RequestBodyLimitLayer;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub worker: WorkerPool,
    pub bus: JobEventBus,
    pub auth: Arc<AuthState>,
}

#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
        }
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
        }
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::CONFLICT,
            message: msg.into(),
        }
    }

    pub fn internal(msg: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: msg.into(),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(err: anyhow::Error) -> Self {
        let msg = format!("{err:#}");
        if msg.contains("duplicate key") || msg.contains("unique constraint") {
            Self::conflict(msg)
        } else {
            Self::internal(msg)
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(err: sqlx::Error) -> Self {
        let msg = err.to_string();
        if msg.contains("duplicate key") || msg.contains("unique constraint") {
            Self::conflict(msg)
        } else {
            Self::internal(msg)
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

pub fn build_api_router(state: AppState) -> Router {
    let auth_state = state.auth.clone();

    let api_routes = Router::new()
        // Profiles
        .route(
            "/profiles",
            get(profiles::list_profiles).post(profiles::create_profile),
        )
        .route(
            "/profiles/{slug}",
            get(profiles::get_profile)
                .patch(profiles::update_profile)
                .delete(profiles::delete_profile),
        )
        .route("/profiles/{slug}/clone", post(profiles::clone_profile))
        .route(
            "/profiles/{slug}/sources",
            put(profiles::set_profile_sources),
        )
        .route(
            "/profiles/{slug}/client-config",
            get(profiles::get_client_config),
        )
        // Explorer & Validation
        .route("/profiles/{slug}/search", get(explorer::search_symbols))
        .route("/profiles/{slug}/source", get(explorer::get_source))
        .route("/profiles/{slug}/bytecode", get(explorer::get_bytecode))
        .route("/profiles/{slug}/validate", get(explorer::validate_hooks))
        .route("/profiles/{slug}/knot", get(explorer::resolve_knot))
        .route("/profiles/{slug}/diff", get(explorer::diff_versions))
        // Minecraft
        .route("/minecraft/manifest", get(minecraft::get_manifest))
        .route("/minecraft/index", post(minecraft::enqueue_index))
        .route("/minecraft/{version}", delete(minecraft::delete_version))
        // Repositories & Maven & Sources
        .route(
            "/repositories",
            get(maven::list_repositories).post(maven::create_repository),
        )
        .route("/repositories/{id}", delete(maven::delete_repository))
        .route("/maven/browse", get(maven::browse_maven))
        .route("/maven/versions", get(maven::list_maven_versions))
        .route("/maven/load", post(maven::load_maven_artifact))
        .route("/sources", get(maven::list_sources))
        .route(
            "/sources/{id}",
            patch(maven::patch_source).delete(maven::delete_source),
        )
        // Jobs & SSE
        .route("/jobs", get(jobs::list_jobs))
        .route("/jobs/stream", get(jobs::stream_jobs))
        .route("/jobs/cancel-all", post(jobs::cancel_all_jobs))
        .route("/jobs/{id}/cancel", post(jobs::cancel_job))
        .route("/jobs/{id}/retry", post(jobs::retry_job))
        // API Tokens
        .route(
            "/tokens",
            get(tokens::list_tokens).post(tokens::create_token),
        )
        .route("/tokens/{id}", delete(tokens::revoke_token))
        // Remote Worker Coordination
        .route("/worker/claim", post(worker::claim_job))
        .route("/worker/jobs/{id}/heartbeat", post(worker::heartbeat_job))
        .route("/worker/jobs/{id}/prepare", post(worker::prepare_source))
        .route("/worker/jobs/{id}/complete", post(worker::complete_job))
        .route("/worker/jobs/{id}/fail", post(worker::fail_job))
        .route("/worker/jobs/{id}/release", post(worker::release_job))
        .layer(RequestBodyLimitLayer::new(32 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            auth_state.clone(),
            auth_mw::require_api_auth,
        ));

    // Remote worker batched ingest (up to 16 MB JSON batch)
    let worker_ingest_routes = Router::new()
        .route("/worker/jobs/{id}/ingest", post(worker::ingest_batch))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(RequestBodyLimitLayer::new(16 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            auth_state.clone(),
            auth_mw::require_api_auth,
        ));

    // Remote worker streaming JAR uploads (streamed straight to disk, up to 512 MB)
    let worker_upload_routes = Router::new()
        .route("/worker/jobs/{id}/artifact", put(worker::upload_artifact))
        .layer(DefaultBodyLimit::disable())
        .layer(RequestBodyLimitLayer::new(512 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            auth_state.clone(),
            auth_mw::require_api_auth,
        ));

    // Workspace sync routes accept tokens with "sync" scope (or admin token)
    let workspace_routes = Router::new()
        .route(
            "/workspaces/{profile_slug}/manifest",
            get(workspace::get_manifest),
        )
        .route(
            "/workspaces/{profile_slug}/sync",
            post(workspace::sync_workspace),
        )
        .layer(RequestBodyLimitLayer::new(32 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(
            auth_state.clone(),
            auth_mw::require_sync_auth,
        ));

    // Public auth & OIDC routes (still protected by host_origin_guard)
    let auth_routes = Router::new()
        .route("/auth/config", get(auth::get_auth_config))
        .route("/auth/me", get(auth::get_me))
        .route("/auth/oidc/login", get(auth::oidc_login))
        .route("/auth/oidc/callback", get(auth::oidc_callback))
        .route("/auth/logout", post(auth::logout))
        .layer(RequestBodyLimitLayer::new(1024 * 1024));

    Router::new()
        .merge(auth_routes)
        .merge(api_routes)
        .merge(worker_ingest_routes)
        .merge(worker_upload_routes)
        .merge(workspace_routes)
        .layer(middleware::from_fn_with_state(
            auth_state,
            auth_mw::host_origin_guard,
        ))
        .with_state(state)
}

#[derive(Embed)]
#[folder = "../../web/dist"]
struct WebAssets;

/// Serve embedded React SPA assets with `index.html` fallback for client-side routes.
pub async fn serve_embedded_spa(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let target = if path.is_empty() { "index.html" } else { path };

    if let Some(file) = WebAssets::get(target) {
        let mime = mime_guess::from_path(target).first_or_octet_stream();
        return (
            StatusCode::OK,
            [(
                header::CONTENT_TYPE,
                HeaderValue::from_str(mime.as_ref())
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
            )],
            file.data,
        )
            .into_response();
    }

    // SPA fallback to index.html for unknown non-API paths
    if let Some(index) = WebAssets::get("index.html") {
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))],
            index.data,
        )
            .into_response();
    }

    (
        StatusCode::NOT_FOUND,
        "Web UI assets not built. Run `npm run build` in web/.",
    )
        .into_response()
}
