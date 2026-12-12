pub mod tools;

use crate::workers::WorkerPool;
use axum::Router;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::sync::Arc;
use tools::McMcpServer;

/// Build the Axum sub-router for `/mcp` backed by `rmcp`'s `StreamableHttpService`
/// in stateless mode (compatible with both legacy `< 2026-07-28` and modern `2026-07-28` MCP clients).
pub fn build_mcp_service(
    worker: WorkerPool,
    allowed_hosts: Vec<String>,
    allowed_origins: Vec<String>,
) -> Router {
    let mut cfg = StreamableHttpServerConfig::default();
    cfg.legacy_session_mode = false;
    cfg.json_response = true;
    // Allow our own auth::host_origin_guard middleware to enforce ALLOWED_HOSTS / ALLOWED_ORIGINS
    // uniformly across /mcp and /api/*, while also passing allowed_hosts to rmcp.
    if !allowed_hosts.is_empty() && !allowed_hosts.iter().any(|h| h == "*") {
        cfg.allowed_hosts = allowed_hosts;
    } else {
        cfg.allowed_hosts = Vec::new();
    }
    if !allowed_origins.is_empty() && !allowed_origins.iter().any(|o| o == "*") {
        cfg.allowed_origins = allowed_origins;
    }

    let service = StreamableHttpService::new(
        move || Ok(McMcpServer::new(worker.clone())),
        Arc::new(LocalSessionManager::default()),
        cfg,
    );

    Router::new().fallback_service(service)
}

/// Extract profile slug from `?profile=<slug>` query parameter or `X-MC-MCP-Profile` HTTP header.
pub fn extract_profile_slug(parts: Option<&axum::http::request::Parts>) -> Option<String> {
    let parts = parts?;
    if let Some(query) = parts.uri.query() {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "profile"
                && !v.is_empty()
            {
                return Some(
                    urlencoding::decode(v)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| v.to_string()),
                );
            }
        }
    }
    if let Some(val) = parts
        .headers
        .get("x-mc-mcp-profile")
        .and_then(|v| v.to_str().ok())
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}
