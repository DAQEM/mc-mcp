use crate::db::{tokens, users::{self, UserRecord}};
use crate::oidc::OidcClient;
use axum::{
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use sqlx::PgPool;
use std::sync::Arc;
use subtle::ConstantTimeEq;

pub const SESSION_COOKIE_NAME: &str = "mc_mcp_session";
pub const OIDC_STATE_COOKIE_NAME: &str = "mc_mcp_oidc_state";

#[derive(Clone)]
pub struct AuthState {
    pub pool: PgPool,
    pub admin_api_token: Option<String>,
    pub public_url: Option<String>,
    pub oidc: Option<OidcClient>,
    pub session_ttl_hours: i64,
    pub cookie_secure: Option<bool>,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedPrincipal {
    pub is_admin: bool,
    pub token_name: String,
    pub scopes: Vec<String>,
    pub user: Option<UserRecord>,
}

impl AuthenticatedPrincipal {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.is_admin || self.scopes.iter().any(|s| s == scope)
    }
}

/// Validates Host and Origin headers against allowlists to prevent DNS rebinding attacks.
pub async fn host_origin_guard(
    State(auth): State<Arc<AuthState>>,
    req: Request,
    next: Next,
) -> Response {
    if !validate_host_header(req.headers(), &auth.allowed_hosts) {
        return (
            StatusCode::FORBIDDEN,
            "Forbidden: Host header is not in ALLOWED_HOSTS",
        )
            .into_response();
    }
    if !validate_origin_header(req.headers(), &auth.allowed_hosts, &auth.allowed_origins) {
        return (
            StatusCode::FORBIDDEN,
            "Forbidden: Origin header is not allowed",
        )
            .into_response();
    }
    next.run(req).await
}

/// Resolves an authenticated principal from a Bearer token (or `?token=...`) or, when permitted,
/// an HttpOnly OIDC session cookie.
pub async fn resolve_principal(
    auth: &AuthState,
    headers: &HeaderMap,
    query: Option<&str>,
    required_scope: &str,
    allow_session_cookie: bool,
) -> Result<Option<AuthenticatedPrincipal>, Response> {
    if let Some(raw_token) = extract_bearer_token_parts(headers, query) {
        if let Some(admin_tok) = auth.admin_api_token.as_deref()
            && !admin_tok.is_empty()
            && constant_time_eq_str(&raw_token, admin_tok)
        {
            return Ok(Some(AuthenticatedPrincipal {
                is_admin: true,
                token_name: "admin".to_string(),
                scopes: vec!["mcp".into(), "api".into(), "sync".into()],
                user: None,
            }));
        }

        return match tokens::verify_token(&auth.pool, &raw_token, required_scope).await {
            Ok(Some(principal)) => Ok(Some(principal)),
            Ok(None) => Ok(None),
            Err(err) => {
                tracing::error!(error = %err, "database error verifying API token");
                Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Authentication backend error",
                )
                    .into_response())
            }
        };
    }

    if allow_session_cookie
        && let Some(session_token) = extract_cookie(headers, SESSION_COOKIE_NAME)
    {
        return match users::verify_session(&auth.pool, &session_token).await {
            Ok(Some(user)) => {
                let label = user
                    .email
                    .as_deref()
                    .unwrap_or(&user.name)
                    .to_string();
                Ok(Some(AuthenticatedPrincipal {
                    is_admin: user.is_admin,
                    token_name: format!("oidc:{label}"),
                    scopes: vec!["mcp".into(), "api".into(), "sync".into()],
                    user: Some(user),
                }))
            }
            Ok(None) => Ok(None),
            Err(err) => {
                tracing::error!(error = %err, "database error verifying user session");
                Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Authentication backend error",
                )
                    .into_response())
            }
        };
    }

    Ok(None)
}

/// Requires `Authorization: Bearer <token>` (or `?token=<token>` for SSE EventSource clients)
/// or an OIDC session cookie (when `allow_session_cookie` is true) and checks the required scope.
pub async fn require_auth_scope(
    auth: &AuthState,
    req: &mut Request,
    required_scope: &str,
    allow_session_cookie: bool,
) -> Result<(), Response> {
    let principal = resolve_principal(
        auth,
        req.headers(),
        req.uri().query(),
        required_scope,
        allow_session_cookie,
    )
    .await?;

    match principal {
        Some(p) => {
            req.extensions_mut().insert(p);
            Ok(())
        }
        None => Err((
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            "Unauthorized: invalid or missing credentials",
        )
            .into_response()),
    }
}

pub async fn require_api_auth(
    State(auth): State<Arc<AuthState>>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Err(resp) = require_auth_scope(&auth, &mut req, "api", true).await {
        return resp;
    }
    next.run(req).await
}

pub async fn require_sync_auth(
    State(auth): State<Arc<AuthState>>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Err(resp) = require_auth_scope(&auth, &mut req, "sync", false).await {
        return resp;
    }
    next.run(req).await
}

pub async fn require_mcp_auth(
    State(auth): State<Arc<AuthState>>,
    mut req: Request,
    next: Next,
) -> Response {
    if let Err(resp) = require_auth_scope(&auth, &mut req, "mcp", false).await {
        return resp;
    }
    next.run(req).await
}

pub fn constant_time_eq_str(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    bool::from(ab.ct_eq(bb))
}

pub fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(header::COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        for pair in raw.split(';') {
            let trimmed = pair.trim();
            if let Some((k, v)) = trimmed.split_once('=')
                && k.trim() == name
            {
                let v = v.trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn extract_bearer_token_parts(headers: &HeaderMap, query: Option<&str>) -> Option<String> {
    if let Some(val) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = val
            .strip_prefix("Bearer ")
            .or_else(|| val.strip_prefix("bearer "))
        {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    // Support EventSource SSE stream query token fallback (?token=...)
    if let Some(query) = query {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=')
                && k == "token"
                && !v.is_empty()
            {
                if let Ok(decoded) = urlencoding::decode(v) {
                    return Some(decoded.into_owned());
                }
                return Some(v.to_string());
            }
        }
    }
    None
}

pub fn is_allowed_host(raw_host: &str, allowed_hosts: &[String]) -> bool {
    if allowed_hosts.is_empty() || allowed_hosts.iter().any(|h| h == "*") {
        return true;
    }
    let hostname = extract_hostname(raw_host);
    allowed_hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(&hostname))
}

pub fn validate_host_header(headers: &HeaderMap, allowed_hosts: &[String]) -> bool {
    if allowed_hosts.is_empty() || allowed_hosts.iter().any(|h| h == "*") {
        return true;
    }
    let Some(raw_host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    is_allowed_host(raw_host, allowed_hosts)
}

pub fn validate_origin_header(
    headers: &HeaderMap,
    allowed_hosts: &[String],
    allowed_origins: &[String],
) -> bool {
    let Some(raw_origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        // Non-browser clients (CLI, MCP clients) normally do not send Origin
        return true;
    };
    if allowed_origins.iter().any(|o| o == "*") {
        return true;
    }
    let norm = raw_origin.trim().trim_end_matches('/').to_ascii_lowercase();
    if allowed_origins
        .iter()
        .any(|o| o.trim_end_matches('/').eq_ignore_ascii_case(&norm))
    {
        return true;
    }
    // Also permit same-host Origin matching ALLOWED_HOSTS
    if let Some(after_scheme) = norm
        .strip_prefix("https://")
        .or_else(|| norm.strip_prefix("http://"))
    {
        let origin_host = extract_hostname(after_scheme);
        if allowed_hosts.is_empty()
            || allowed_hosts
                .iter()
                .any(|h| h == "*" || h.eq_ignore_ascii_case(&origin_host))
        {
            return true;
        }
    }
    false
}

fn extract_hostname(host_port: &str) -> String {
    let trimmed = host_port.trim();
    if trimmed.starts_with('[') {
        // IPv6 literal like [::1]:8080
        trimmed
            .trim_start_matches('[')
            .split(']')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    } else {
        trimmed
            .split(':')
            .next()
            .unwrap_or(trimmed)
            .to_ascii_lowercase()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn host_header_validation_blocks_dns_rebinding() {
        let allowed = vec!["localhost".to_string(), "127.0.0.1".to_string()];
        let mut ok_headers = HeaderMap::new();
        ok_headers.insert(header::HOST, HeaderValue::from_static("localhost:8080"));
        assert!(validate_host_header(&ok_headers, &allowed));

        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(header::HOST, HeaderValue::from_static("evil.attacker.com"));
        assert!(!validate_host_header(&bad_headers, &allowed));

        let empty_headers = HeaderMap::new();
        assert!(!validate_host_header(&empty_headers, &allowed));
    }

    #[test]
    fn origin_header_validation_checks_allowlists() {
        let allowed_hosts = vec!["mc.example.com".to_string()];
        let allowed_origins = vec!["https://ui.example.com".to_string()];

        let mut ok1 = HeaderMap::new();
        ok1.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://mc.example.com"),
        );
        assert!(validate_origin_header(&ok1, &allowed_hosts, &allowed_origins));

        let mut ok2 = HeaderMap::new();
        ok2.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://ui.example.com"),
        );
        assert!(validate_origin_header(&ok2, &allowed_hosts, &allowed_origins));

        let mut bad = HeaderMap::new();
        bad.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.attacker.com"),
        );
        assert!(!validate_origin_header(&bad, &allowed_hosts, &allowed_origins));
    }

    #[test]
    fn cookie_extraction_handles_multiple_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_static("foo=bar; mc_mcp_session=secret-123; theme=dark"),
        );
        assert_eq!(
            extract_cookie(&headers, SESSION_COOKIE_NAME).as_deref(),
            Some("secret-123")
        );
        assert_eq!(extract_cookie(&headers, "missing"), None);
    }
}
