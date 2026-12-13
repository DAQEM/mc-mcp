use crate::api::{ApiError, ApiResult, AppState};
use crate::auth::{
    AuthState, OIDC_STATE_COOKIE_NAME, SESSION_COOKIE_NAME, constant_time_eq_str, extract_cookie,
    is_allowed_host, resolve_principal,
};
use crate::db::users;
use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct OidcCallbackQuery {
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub error_description: Option<String>,
}

/// Public auth capability discovery endpoint used by the SPA login page.
pub async fn get_auth_config(State(state): State<AppState>) -> Json<serde_json::Value> {
    let oidc_enabled = state.auth.oidc.is_some();
    let oidc_provider_name = state
        .auth
        .oidc
        .as_ref()
        .map(|o| o.config().provider_name.clone());

    Json(serde_json::json!({
        "oidc_enabled": oidc_enabled,
        "oidc_provider_name": oidc_provider_name,
        "token_login_enabled": true,
        "local_workers": state.worker.local_workers,
    }))
}

/// Returns the currently authenticated user or token principal (or `{ authenticated: false }`).
pub async fn get_me(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    match resolve_principal(&state.auth, &headers, uri.query(), "api", true).await {
        Ok(Some(principal)) => {
            let auth_method = if principal.user.is_some() {
                "oidc"
            } else {
                "token"
            };
            let user_json = principal.user.map(|u| {
                serde_json::json!({
                    "id": u.id,
                    "name": u.name,
                    "email": u.email,
                    "preferred_username": u.preferred_username,
                    "avatar_url": u.avatar_url,
                    "is_admin": u.is_admin,
                })
            });
            Json(serde_json::json!({
                "authenticated": true,
                "auth_method": auth_method,
                "is_admin": principal.is_admin,
                "token_name": principal.token_name,
                "scopes": principal.scopes,
                "user": user_json,
            }))
            .into_response()
        }
        Ok(None) => Json(serde_json::json!({
            "authenticated": false,
        }))
        .into_response(),
        Err(resp) => resp,
    }
}

/// Initiates the OIDC Authorization Code + PKCE flow and redirects the browser to the IdP.
pub async fn oidc_login(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let Some(oidc) = &state.auth.oidc else {
        return Err(ApiError::not_found("OIDC authentication is not configured"));
    };

    let redirect_uri = resolve_redirect_uri(&state.auth, &headers)?;
    let auth_req = oidc
        .build_authorization_request(&redirect_uri)
        .await
        .map_err(|err| {
            tracing::error!(error = %err, "failed to initialize OIDC login");
            ApiError::internal(format!("OIDC provider discovery failed: {err}"))
        })?;

    users::create_oidc_auth_state(
        &state.pool,
        &auth_req.state,
        &auth_req.nonce,
        &auth_req.pkce_verifier,
        &redirect_uri,
    )
    .await?;

    let secure = should_use_secure_cookie(&state.auth, &headers);
    let state_cookie = build_cookie(
        OIDC_STATE_COOKIE_NAME,
        &auth_req.state,
        "/api/auth/oidc",
        600,
        secure,
    );

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::LOCATION,
        HeaderValue::from_str(&auth_req.url)
            .map_err(|e| ApiError::internal(format!("invalid authorization URL: {e}")))?,
    );
    resp_headers.append(
        header::SET_COOKIE,
        HeaderValue::from_str(&state_cookie)
            .map_err(|e| ApiError::internal(format!("invalid cookie header: {e}")))?,
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );

    Ok((StatusCode::FOUND, resp_headers).into_response())
}

/// Handles the OIDC redirect callback, verifies the ID token & UserInfo, creates an admin user
/// and session cookie, and redirects back to the Web UI.
pub async fn oidc_callback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OidcCallbackQuery>,
) -> Response {
    let secure = should_use_secure_cookie(&state.auth, &headers);
    let clear_state = clear_cookie(OIDC_STATE_COOKIE_NAME, "/api/auth/oidc", secure);

    let Some(oidc) = &state.auth.oidc else {
        return redirect_with_error("OIDC authentication is not configured", &clear_state);
    };

    if let Some(err_code) = query.error {
        let msg = query
            .error_description
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(err_code);
        tracing::warn!(error = %msg, "OIDC provider returned error on callback");
        return redirect_with_error(&format!("Sign-in cancelled or failed: {msg}"), &clear_state);
    }

    let (Some(code), Some(cb_state)) = (query.code, query.state) else {
        return redirect_with_error("Missing OIDC authorization code or state", &clear_state);
    };

    let Some(cookie_state) = extract_cookie(&headers, OIDC_STATE_COOKIE_NAME) else {
        tracing::warn!("OIDC callback missing state cookie");
        return redirect_with_error(
            "Sign-in session expired or blocked cookie. Please try again.",
            &clear_state,
        );
    };

    if !constant_time_eq_str(&cookie_state, &cb_state) {
        tracing::warn!("OIDC callback state cookie mismatch");
        return redirect_with_error("Invalid OIDC state parameter. Please try again.", &clear_state);
    }

    let stored_state = match users::consume_oidc_auth_state(&state.pool, &cb_state).await {
        Ok(Some(rec)) => rec,
        Ok(None) => {
            return redirect_with_error(
                "Sign-in request expired or already used. Please try again.",
                &clear_state,
            );
        }
        Err(err) => {
            tracing::error!(error = %err, "database error consuming OIDC state");
            return redirect_with_error("Authentication backend error", &clear_state);
        }
    };

    let profile = match oidc
        .exchange_and_verify(
            &code,
            &stored_state.redirect_uri,
            &stored_state.pkce_verifier,
            &stored_state.nonce,
        )
        .await
    {
        Ok(p) => p,
        Err(err) => {
            tracing::error!(error = %err, "OIDC token exchange or verification failed");
            return redirect_with_error(
                "OIDC verification failed. Check server logs for details.",
                &clear_state,
            );
        }
    };

    let user = match users::upsert_oidc_user(
        &state.pool,
        &profile.issuer,
        &profile.subject,
        profile.email.as_deref(),
        &profile.name,
        profile.preferred_username.as_deref(),
        profile.avatar_url.as_deref(),
    )
    .await
    {
        Ok(u) => u,
        Err(err) => {
            tracing::error!(error = %err, "failed to upsert OIDC user");
            return redirect_with_error("Failed to save user profile", &clear_state);
        }
    };

    let raw_session = match users::create_session(
        &state.pool,
        user.id,
        state.auth.session_ttl_hours,
    )
    .await
    {
        Ok(tok) => tok,
        Err(err) => {
            tracing::error!(error = %err, "failed to create user session");
            return redirect_with_error("Failed to create session", &clear_state);
        }
    };

    let max_age_secs = state.auth.session_ttl_hours.max(1) * 3600;
    let session_cookie = build_cookie(SESSION_COOKIE_NAME, &raw_session, "/", max_age_secs, secure);

    tracing::info!(
        user_id = user.id,
        name = %user.name,
        email = ?user.email,
        "OIDC user signed in as admin"
    );

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::LOCATION, HeaderValue::from_static("/"));
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    if let Ok(v) = HeaderValue::from_str(&clear_state) {
        resp_headers.append(header::SET_COOKIE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&session_cookie) {
        resp_headers.append(header::SET_COOKIE, v);
    }

    (StatusCode::FOUND, resp_headers).into_response()
}

/// Logs out the current OIDC browser session and clears the session cookie.
pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(session_token) = extract_cookie(&headers, SESSION_COOKIE_NAME)
        && let Err(err) = users::delete_session(&state.pool, &session_token).await
    {
        tracing::warn!(error = %err, "failed to delete session on logout");
    }

    let secure = should_use_secure_cookie(&state.auth, &headers);
    let clear_session = clear_cookie(SESSION_COOKIE_NAME, "/", secure);

    let mut resp_headers = HeaderMap::new();
    if let Ok(v) = HeaderValue::from_str(&clear_session) {
        resp_headers.append(header::SET_COOKIE, v);
    }
    (StatusCode::NO_CONTENT, resp_headers).into_response()
}

fn redirect_with_error(message: &str, clear_state_cookie: &str) -> Response {
    let encoded = urlencoding::encode(message);
    let target = format!("/?auth_error={encoded}");
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::LOCATION,
        HeaderValue::from_str(&target).unwrap_or_else(|_| HeaderValue::from_static("/")),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    if let Ok(v) = HeaderValue::from_str(clear_state_cookie) {
        resp_headers.append(header::SET_COOKIE, v);
    }
    (StatusCode::FOUND, resp_headers).into_response()
}

fn resolve_redirect_uri(auth: &AuthState, headers: &HeaderMap) -> ApiResult<String> {
    if let Some(oidc) = &auth.oidc
        && let Some(explicit) = &oidc.config().redirect_uri
    {
        return Ok(explicit.clone());
    }
    if let Some(public_url) = &auth.public_url {
        return Ok(format!(
            "{}/api/auth/oidc/callback",
            public_url.trim_end_matches('/')
        ));
    }

    let scheme = first_forwarded_value(headers, "x-forwarded-proto")
        .filter(|s| s.eq_ignore_ascii_case("https") || s.eq_ignore_ascii_case("http"))
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "http".to_string());

    let host = first_forwarded_value(headers, "x-forwarded-host")
        .filter(|h| is_allowed_host(h, &auth.allowed_hosts))
        .or_else(|| {
            headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| {
            ApiError::bad_request(
                "Unable to determine redirect URI: set OIDC_REDIRECT_URI or PUBLIC_URL",
            )
        })?;

    Ok(format!("{scheme}://{host}/api/auth/oidc/callback"))
}

fn should_use_secure_cookie(auth: &AuthState, headers: &HeaderMap) -> bool {
    if let Some(explicit) = auth.cookie_secure {
        return explicit;
    }
    if let Some(proto) = first_forwarded_value(headers, "x-forwarded-proto")
        && proto.eq_ignore_ascii_case("https")
    {
        return true;
    }
    if let Some(url) = auth.public_url.as_deref()
        && url.to_ascii_lowercase().starts_with("https://")
    {
        return true;
    }
    if let Some(oidc) = &auth.oidc
        && let Some(uri) = oidc.config().redirect_uri.as_deref()
        && uri.to_ascii_lowercase().starts_with("https://")
    {
        return true;
    }
    false
}

fn first_forwarded_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(',').next())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn build_cookie(
    name: &str,
    value: &str,
    path: &str,
    max_age_secs: i64,
    secure: bool,
) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{name}={value}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}{secure_attr}"
    )
}

fn clear_cookie(name: &str, path: &str, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!("{name}=; Path={path}; HttpOnly; SameSite=Lax; Max-Age=0{secure_attr}")
}
