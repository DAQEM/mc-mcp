use anyhow::Result;
use chrono::{DateTime, Utc};
use mc_mcp_core::model::{ProfileRecord, ProfileSourceEntry, ProfileWithSources};
use sqlx::{FromRow, PgPool};

#[derive(Debug, FromRow)]
struct ProfileRow {
    id: i32,
    slug: String,
    display_name: String,
    mc_version: String,
    is_default: bool,
    knot_config: serde_json::Value,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl From<ProfileRow> for ProfileRecord {
    fn from(r: ProfileRow) -> Self {
        Self {
            id: r.id,
            slug: r.slug,
            display_name: r.display_name,
            mc_version: r.mc_version,
            is_default: r.is_default,
            knot_config: r.knot_config,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, FromRow)]
struct ProfileSourceRow {
    source_id: i32,
    priority: i32,
    tier: String,
    origin: String,
    version: String,
    status: String,
    enabled: bool,
    symbol_count: i32,
    sources_jar_path: Option<String>,
    binary_jar_path: Option<String>,
}

impl From<ProfileSourceRow> for ProfileSourceEntry {
    fn from(r: ProfileSourceRow) -> Self {
        Self {
            source_id: r.source_id,
            priority: r.priority,
            tier: r.tier,
            origin: r.origin,
            version: r.version,
            status: r.status,
            enabled: r.enabled,
            symbol_count: r.symbol_count,
            sources_jar_path: r.sources_jar_path,
            binary_jar_path: r.binary_jar_path,
        }
    }
}

pub async fn list_profiles(pool: &PgPool) -> Result<Vec<ProfileWithSources>> {
    let rows = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        FROM profiles
        ORDER BY is_default DESC, slug ASC
        "#,
    )
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let profile: ProfileRecord = row.into();
        let sources = get_profile_sources(pool, profile.id).await?;
        out.push(ProfileWithSources { profile, sources });
    }
    Ok(out)
}

pub async fn get_profile_by_slug(
    pool: &PgPool,
    slug: &str,
) -> Result<Option<ProfileWithSources>> {
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        FROM profiles
        WHERE slug = $1
        "#,
    )
    .bind(slug)
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let profile: ProfileRecord = row.into();
    let sources = get_profile_sources(pool, profile.id).await?;
    Ok(Some(ProfileWithSources { profile, sources }))
}

pub async fn get_default_profile(pool: &PgPool) -> Result<Option<ProfileWithSources>> {
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        FROM profiles
        WHERE is_default = TRUE
        ORDER BY id ASC
        LIMIT 1
        "#,
    )
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let profile: ProfileRecord = row.into();
    let sources = get_profile_sources(pool, profile.id).await?;
    Ok(Some(ProfileWithSources { profile, sources }))
}

/// Resolve an optional slug: use slug if provided, otherwise default profile.
pub async fn resolve_profile(
    pool: &PgPool,
    slug: Option<&str>,
) -> Result<Option<ProfileWithSources>> {
    match slug.map(str::trim).filter(|s| !s.is_empty()) {
        Some("default") => {
            if let Some(p) = get_profile_by_slug(pool, "default").await? {
                Ok(Some(p))
            } else {
                get_default_profile(pool).await
            }
        }
        Some(s) => get_profile_by_slug(pool, s).await,
        None => get_default_profile(pool).await,
    }
}

pub async fn get_profile_sources(
    pool: &PgPool,
    profile_id: i32,
) -> Result<Vec<ProfileSourceEntry>> {
    let rows = sqlx::query_as::<_, ProfileSourceRow>(
        r#"
        SELECT ps.source_id, ps.priority, s.tier, s.origin, s.version, s.status, s.enabled,
               s.symbol_count, s.sources_jar_path, s.binary_jar_path
        FROM profile_sources ps
        JOIN sources s ON s.id = ps.source_id
        WHERE ps.profile_id = $1
        ORDER BY ps.priority DESC, s.origin ASC, s.version DESC
        "#,
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn create_profile(
    pool: &PgPool,
    slug: &str,
    display_name: &str,
    mc_version: &str,
    is_default: bool,
    knot_config: Option<serde_json::Value>,
) -> Result<ProfileWithSources> {
    let mut tx = pool.begin().await?;
    if is_default {
        sqlx::query("UPDATE profiles SET is_default = FALSE WHERE is_default = TRUE")
            .execute(&mut *tx)
            .await?;
    }
    let cfg = knot_config.unwrap_or_else(|| {
        serde_json::json!({
            "service_loader_discovery": true,
            "platform_annotations": [],
            "module_names": ["common", "fabric", "neoforge"]
        })
    });
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        INSERT INTO profiles (slug, display_name, mc_version, is_default, knot_config)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        "#,
    )
    .bind(slug)
    .bind(display_name)
    .bind(mc_version)
    .bind(is_default)
    .bind(&cfg)
    .fetch_one(&mut *tx)
    .await?;

    // Auto-attach vanilla Minecraft source if already indexed for this mc_version
    let vanilla_id: Option<i32> = sqlx::query_scalar(
        "SELECT id FROM sources WHERE tier = 'vanilla' AND origin = 'minecraft' AND version = $1",
    )
    .bind(mc_version)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(sid) = vanilla_id {
        sqlx::query(
            "INSERT INTO profile_sources (profile_id, source_id, priority) VALUES ($1, $2, 10) ON CONFLICT DO NOTHING",
        )
        .bind(row.id)
        .bind(sid)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let profile: ProfileRecord = row.into();
    let sources = get_profile_sources(pool, profile.id).await?;
    Ok(ProfileWithSources { profile, sources })
}

pub async fn update_profile(
    pool: &PgPool,
    slug: &str,
    display_name: Option<&str>,
    mc_version: Option<&str>,
    is_default: Option<bool>,
    knot_config: Option<serde_json::Value>,
) -> Result<Option<ProfileWithSources>> {
    let mut tx = pool.begin().await?;
    if is_default == Some(true) {
        sqlx::query("UPDATE profiles SET is_default = FALSE WHERE is_default = TRUE")
            .execute(&mut *tx)
            .await?;
    }
    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        UPDATE profiles
        SET display_name = COALESCE($2, display_name),
            mc_version = COALESCE($3, mc_version),
            is_default = COALESCE($4, is_default),
            knot_config = COALESCE($5, knot_config),
            updated_at = NOW()
        WHERE slug = $1
        RETURNING id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        "#,
    )
    .bind(slug)
    .bind(display_name)
    .bind(mc_version)
    .bind(is_default)
    .bind(&knot_config)
    .fetch_optional(&mut *tx)
    .await?;

    tx.commit().await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let profile: ProfileRecord = row.into();
    let sources = get_profile_sources(pool, profile.id).await?;
    Ok(Some(ProfileWithSources { profile, sources }))
}

pub async fn delete_profile(pool: &PgPool, slug: &str) -> Result<bool> {
    let res = sqlx::query("DELETE FROM profiles WHERE slug = $1")
        .bind(slug)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn clone_profile(
    pool: &PgPool,
    source_slug: &str,
    new_slug: &str,
    display_name: &str,
    mc_version: Option<&str>,
    is_default: bool,
    include_workspace_sources: bool,
) -> Result<Option<ProfileWithSources>> {
    let mut tx = pool.begin().await?;

    let src = sqlx::query_as::<_, ProfileRow>(
        r#"
        SELECT id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        FROM profiles
        WHERE slug = $1
        "#,
    )
    .bind(source_slug)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(src) = src else {
        return Ok(None);
    };

    if is_default {
        sqlx::query("UPDATE profiles SET is_default = FALSE WHERE is_default = TRUE")
            .execute(&mut *tx)
            .await?;
    }

    let resolved_mc_version = mc_version
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or(&src.mc_version);

    let row = sqlx::query_as::<_, ProfileRow>(
        r#"
        INSERT INTO profiles (slug, display_name, mc_version, is_default, knot_config)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id, slug, display_name, mc_version, is_default, knot_config, created_at, updated_at
        "#,
    )
    .bind(new_slug)
    .bind(display_name)
    .bind(resolved_mc_version)
    .bind(is_default)
    .bind(&src.knot_config)
    .fetch_one(&mut *tx)
    .await?;

    if include_workspace_sources {
        sqlx::query(
            r#"
            INSERT INTO profile_sources (profile_id, source_id, priority)
            SELECT $1, source_id, priority
            FROM profile_sources
            WHERE profile_id = $2
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(row.id)
        .bind(src.id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            r#"
            INSERT INTO profile_sources (profile_id, source_id, priority)
            SELECT $1, ps.source_id, ps.priority
            FROM profile_sources ps
            JOIN sources s ON s.id = ps.source_id
            WHERE ps.profile_id = $2 AND s.tier != 'workspace'
            ON CONFLICT DO NOTHING
            "#,
        )
        .bind(row.id)
        .bind(src.id)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let profile: ProfileRecord = row.into();
    let sources = get_profile_sources(pool, profile.id).await?;
    Ok(Some(ProfileWithSources { profile, sources }))
}

pub async fn set_profile_sources(
    pool: &PgPool,
    profile_id: i32,
    attachments: &[(i32, i32)],
) -> Result<Vec<ProfileSourceEntry>> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM profile_sources WHERE profile_id = $1")
        .bind(profile_id)
        .execute(&mut *tx)
        .await?;
    for &(source_id, priority) in attachments {
        sqlx::query(
            r#"
            INSERT INTO profile_sources (profile_id, source_id, priority)
            VALUES ($1, $2, $3)
            ON CONFLICT (profile_id, source_id) DO UPDATE SET priority = EXCLUDED.priority
            "#,
        )
        .bind(profile_id)
        .bind(source_id)
        .bind(priority)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE profiles SET updated_at = NOW() WHERE id = $1")
        .bind(profile_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    get_profile_sources(pool, profile_id).await
}

pub async fn attach_source_to_profile(
    pool: &PgPool,
    profile_id: i32,
    source_id: i32,
    priority: i32,
) -> Result<()> {
    sqlx::query(
        r#"
        INSERT INTO profile_sources (profile_id, source_id, priority)
        VALUES ($1, $2, $3)
        ON CONFLICT (profile_id, source_id) DO UPDATE SET priority = EXCLUDED.priority
        "#,
    )
    .bind(profile_id)
    .bind(source_id)
    .bind(priority)
    .execute(pool)
    .await?;
    Ok(())
}
