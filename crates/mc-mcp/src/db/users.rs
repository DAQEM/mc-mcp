use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use mc_mcp_core::model::sha256_hex;
use rand::Rng;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct UserRecord {
    pub id: i32,
    pub oidc_issuer: String,
    pub oidc_subject: String,
    pub email: Option<String>,
    pub name: String,
    pub preferred_username: Option<String>,
    pub avatar_url: Option<String>,
    pub is_admin: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub last_login_at: DateTime<Utc>,
}

#[derive(Debug, Clone, FromRow)]
pub struct OidcAuthStateRecord {
    pub state: String,
    pub nonce: String,
    pub pkce_verifier: String,
    pub redirect_uri: String,
}

#[derive(Debug, FromRow)]
struct SessionUserRow {
    session_id: Uuid,
    last_seen_at: DateTime<Utc>,
    id: i32,
    oidc_issuer: String,
    oidc_subject: String,
    email: Option<String>,
    name: String,
    preferred_username: Option<String>,
    avatar_url: Option<String>,
    is_admin: bool,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_login_at: DateTime<Utc>,
}

/// Upserts an OIDC user and always grants admin privileges so authenticated users
/// can manage profiles, sources, and agent API keys.
pub async fn upsert_oidc_user(
    pool: &PgPool,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
    name: &str,
    preferred_username: Option<&str>,
    avatar_url: Option<&str>,
) -> Result<UserRecord> {
    let row = sqlx::query_as::<_, UserRecord>(
        r#"
        INSERT INTO users (
            oidc_issuer,
            oidc_subject,
            email,
            name,
            preferred_username,
            avatar_url,
            is_admin,
            updated_at,
            last_login_at
        )
        VALUES ($1, $2, $3, $4, $5, $6, TRUE, NOW(), NOW())
        ON CONFLICT (oidc_issuer, oidc_subject) DO UPDATE SET
            email = EXCLUDED.email,
            name = EXCLUDED.name,
            preferred_username = EXCLUDED.preferred_username,
            avatar_url = EXCLUDED.avatar_url,
            is_admin = TRUE,
            updated_at = NOW(),
            last_login_at = NOW()
        RETURNING
            id, oidc_issuer, oidc_subject, email, name,
            preferred_username, avatar_url, is_admin,
            created_at, updated_at, last_login_at
        "#,
    )
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .bind(name)
    .bind(preferred_username)
    .bind(avatar_url)
    .fetch_one(pool)
    .await?;

    Ok(row)
}

pub async fn create_session(pool: &PgPool, user_id: i32, ttl_hours: i64) -> Result<String> {
    let mut random_bytes = [0u8; 32];
    rand::rng().fill(&mut random_bytes);
    let raw_token = URL_SAFE_NO_PAD.encode(random_bytes);
    let token_hash = sha256_hex(raw_token.as_bytes());
    let expires_at = Utc::now() + Duration::hours(ttl_hours.max(1));

    // Opportunistically prune expired sessions
    let _ = sqlx::query("DELETE FROM user_sessions WHERE expires_at <= NOW()")
        .execute(pool)
        .await;

    sqlx::query(
        r#"
        INSERT INTO user_sessions (id, user_id, token_hash, expires_at)
        VALUES ($1, $2, $3, $4)
        "#,
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(&token_hash)
    .bind(expires_at)
    .execute(pool)
    .await?;

    Ok(raw_token)
}

pub async fn verify_session(pool: &PgPool, raw_token: &str) -> Result<Option<UserRecord>> {
    let token_hash = sha256_hex(raw_token.as_bytes());
    let row = sqlx::query_as::<_, SessionUserRow>(
        r#"
        SELECT
            s.id AS session_id,
            s.last_seen_at,
            u.id,
            u.oidc_issuer,
            u.oidc_subject,
            u.email,
            u.name,
            u.preferred_username,
            u.avatar_url,
            u.is_admin,
            u.created_at,
            u.updated_at,
            u.last_login_at
        FROM user_sessions s
        JOIN users u ON u.id = s.user_id
        WHERE s.token_hash = $1 AND s.expires_at > NOW()
        "#,
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    if Utc::now() - row.last_seen_at > Duration::minutes(5) {
        let _ = sqlx::query("UPDATE user_sessions SET last_seen_at = NOW() WHERE id = $1")
            .bind(row.session_id)
            .execute(pool)
            .await;
    }

    Ok(Some(UserRecord {
        id: row.id,
        oidc_issuer: row.oidc_issuer,
        oidc_subject: row.oidc_subject,
        email: row.email,
        name: row.name,
        preferred_username: row.preferred_username,
        avatar_url: row.avatar_url,
        is_admin: row.is_admin,
        created_at: row.created_at,
        updated_at: row.updated_at,
        last_login_at: row.last_login_at,
    }))
}

pub async fn delete_session(pool: &PgPool, raw_token: &str) -> Result<()> {
    let token_hash = sha256_hex(raw_token.as_bytes());
    sqlx::query("DELETE FROM user_sessions WHERE token_hash = $1")
        .bind(&token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn create_oidc_auth_state(
    pool: &PgPool,
    state: &str,
    nonce: &str,
    pkce_verifier: &str,
    redirect_uri: &str,
) -> Result<()> {
    // Opportunistically clean up expired states
    let _ = sqlx::query("DELETE FROM oidc_auth_states WHERE expires_at <= NOW()")
        .execute(pool)
        .await;

    let expires_at = Utc::now() + Duration::minutes(10);
    sqlx::query(
        r#"
        INSERT INTO oidc_auth_states (state, nonce, pkce_verifier, redirect_uri, expires_at)
        VALUES ($1, $2, $3, $4, $5)
        "#,
    )
    .bind(state)
    .bind(nonce)
    .bind(pkce_verifier)
    .bind(redirect_uri)
    .bind(expires_at)
    .execute(pool)
    .await?;

    Ok(())
}

pub async fn consume_oidc_auth_state(
    pool: &PgPool,
    state: &str,
) -> Result<Option<OidcAuthStateRecord>> {
    let row = sqlx::query_as::<_, OidcAuthStateRecord>(
        r#"
        DELETE FROM oidc_auth_states
        WHERE state = $1 AND expires_at > NOW()
        RETURNING state, nonce, pkce_verifier, redirect_uri
        "#,
    )
    .bind(state)
    .fetch_optional(pool)
    .await?;

    Ok(row)
}
