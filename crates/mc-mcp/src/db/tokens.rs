use crate::auth::AuthenticatedPrincipal;
use anyhow::Result;
use chrono::{DateTime, Utc};
use mc_mcp_core::model::{ApiTokenRecord, sha256_hex};
use rand::Rng;
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
struct TokenRow {
    id: i32,
    name: String,
    token_prefix: String,
    raw_token: Option<String>,
    scopes: serde_json::Value,
    last_used_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    revoked_at: Option<DateTime<Utc>>,
}

impl From<TokenRow> for ApiTokenRecord {
    fn from(r: TokenRow) -> Self {
        Self {
            id: r.id,
            name: r.name,
            token_prefix: r.token_prefix,
            token: r.raw_token,
            scopes: r.scopes,
            last_used_at: r.last_used_at,
            created_at: r.created_at,
            revoked_at: r.revoked_at,
        }
    }
}

pub async fn create_token(
    pool: &PgPool,
    name: &str,
    scopes: &[String],
) -> Result<(ApiTokenRecord, String)> {
    let mut random_bytes = [0u8; 32];
    rand::rng().fill(&mut random_bytes);
    let raw_secret = format!("mcmcp_{}", hex::encode(random_bytes));
    let prefix = raw_secret.chars().take(14).collect::<String>();
    let hash = sha256_hex(raw_secret.as_bytes());
    let scopes_json = serde_json::to_value(scopes)?;

    let row = sqlx::query_as::<_, TokenRow>(
        r#"
        INSERT INTO api_tokens (name, token_prefix, token_hash, raw_token, scopes)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, name, token_prefix, raw_token, scopes, last_used_at, created_at, revoked_at
        "#,
    )
    .bind(name)
    .bind(&prefix)
    .bind(&hash)
    .bind(&raw_secret)
    .bind(&scopes_json)
    .fetch_one(pool)
    .await?;

    Ok((row.into(), raw_secret))
}

pub async fn verify_token(
    pool: &PgPool,
    raw_token: &str,
    required_scope: &str,
) -> Result<Option<AuthenticatedPrincipal>> {
    let hash = sha256_hex(raw_token.as_bytes());
    let row = sqlx::query_as::<_, TokenRow>(
        r#"
        SELECT id, name, token_prefix, raw_token, scopes, last_used_at, created_at, revoked_at
        FROM api_tokens
        WHERE token_hash = $1 AND revoked_at IS NULL
        "#,
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };

    let scopes: Vec<String> = serde_json::from_value(row.scopes).unwrap_or_default();
    if !scopes.iter().any(|s| s == required_scope) {
        return Ok(None);
    }

    let _ = sqlx::query("UPDATE api_tokens SET last_used_at = NOW() WHERE id = $1")
        .bind(row.id)
        .execute(pool)
        .await;

    Ok(Some(AuthenticatedPrincipal {
        is_admin: false,
        token_name: row.name,
        scopes,
        user: None,
    }))
}

pub async fn list_tokens(pool: &PgPool) -> Result<Vec<ApiTokenRecord>> {
    let rows = sqlx::query_as::<_, TokenRow>(
        r#"
        SELECT id, name, token_prefix, raw_token, scopes, last_used_at, created_at, revoked_at
        FROM api_tokens
        ORDER BY created_at DESC
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn revoke_token(pool: &PgPool, id: i32) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE api_tokens SET revoked_at = NOW() WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}
