use anyhow::Result;
use mc_mcp_core::model::{ResourceSearchHit, SymbolSearchHit};
use sqlx::{FromRow, PgPool};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, FromRow)]
struct SymbolHitRow {
    id: i64,
    source_id: i32,
    source_tier: String,
    source_origin: String,
    source_version: String,
    priority: i32,
    file_path: String,
    fqcn: String,
    simple_name: String,
    member_name: Option<String>,
    kind: String,
    signature: String,
    jvm_descriptor: Option<String>,
    access_flags: Option<i32>,
    super_fqcn: Option<String>,
    interfaces: serde_json::Value,
    annotations: serde_json::Value,
    line_start: Option<i32>,
    line_end: Option<i32>,
    javadoc: Option<String>,
    score: f64,
}

impl From<SymbolHitRow> for SymbolSearchHit {
    fn from(r: SymbolHitRow) -> Self {
        let source_tag = format!("{}:{}@{}", r.source_tier, r.source_origin, r.source_version);
        Self {
            id: r.id,
            source_id: r.source_id,
            source_tier: r.source_tier,
            source_origin: r.source_origin,
            source_version: r.source_version,
            source_tag,
            priority: r.priority,
            file_path: r.file_path,
            fqcn: r.fqcn,
            simple_name: r.simple_name,
            member_name: r.member_name,
            kind: r.kind,
            signature: r.signature,
            jvm_descriptor: r.jvm_descriptor,
            access_flags: r.access_flags,
            super_fqcn: r.super_fqcn,
            interfaces: r.interfaces,
            annotations: r.annotations,
            line_start: r.line_start,
            line_end: r.line_end,
            javadoc: r.javadoc,
            score: r.score,
        }
    }
}

#[derive(Debug, FromRow)]
struct ResourceHitRow {
    id: i64,
    source_id: i32,
    source_tier: String,
    source_origin: String,
    source_version: String,
    namespace: String,
    category: String,
    resource_path: String,
    keys: serde_json::Value,
}

impl From<ResourceHitRow> for ResourceSearchHit {
    fn from(r: ResourceHitRow) -> Self {
        Self {
            id: r.id,
            source_id: r.source_id,
            source_tag: format!("{}:{}@{}", r.source_tier, r.source_origin, r.source_version),
            namespace: r.namespace,
            category: r.category,
            resource_path: r.resource_path,
            keys: r.keys,
        }
    }
}

/// Ranked symbol search within a Profile combining exact FQCN/simple_name match,
/// PostgreSQL `tsvector` rank, `pg_trgm` similarity, and Profile source priority.
/// Applies deterministic three-tier shadowing (workspace 100 > maven 50 > vanilla 10)
/// so higher-priority classes shadow lower-priority classes of the same FQCN.
pub async fn search_symbols(
    pool: &PgPool,
    profile_id: i32,
    query: &str,
    tier: Option<&str>,
    origin: Option<&str>,
    kind: Option<&str>,
    limit: u32,
) -> Result<Vec<SymbolSearchHit>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let lim = limit.clamp(1, 100) as i64;
    let like_pat = format!("%{}%", q.to_ascii_lowercase());

    // Fetch slightly more rows before deduplicating shadowed (fqcn, member_name, jvm_descriptor)
    let fetch_lim = (lim * 3).min(300);

    let rows = sqlx::query_as::<_, SymbolHitRow>(
        r#"
        WITH ranked AS (
            SELECT
                sym.id,
                sym.source_id,
                s.tier AS source_tier,
                s.origin AS source_origin,
                s.version AS source_version,
                ps.priority,
                sym.file_path,
                sym.fqcn,
                sym.simple_name,
                sym.member_name,
                sym.kind,
                sym.signature,
                sym.jvm_descriptor,
                sym.access_flags,
                sym.super_fqcn,
                sym.interfaces,
                sym.annotations,
                sym.line_start,
                sym.line_end,
                sym.javadoc,
                (
                    CASE WHEN lower(sym.fqcn) = lower($2) AND sym.member_name IS NULL THEN 100.0
                         WHEN lower(sym.fqcn) = lower($2) THEN 60.0
                         WHEN lower(sym.simple_name) = lower($2) AND sym.member_name IS NULL THEN 80.0
                         WHEN lower(coalesce(sym.member_name, '')) = lower($2) THEN 70.0
                         ELSE 0.0 END
                    + COALESCE(ts_rank_cd(sym.search_vec, websearch_to_tsquery('simple', $2)), 0.0) * 35.0
                    + GREATEST(similarity(sym.fqcn, $2), similarity(sym.simple_name, $2)) * 25.0
                    + (ps.priority::float8 / 100.0) * 5.0
                )::float8 AS score
            FROM symbols sym
            JOIN profile_sources ps ON ps.source_id = sym.source_id
            JOIN sources s ON s.id = sym.source_id
            WHERE ps.profile_id = $1
              AND s.enabled = TRUE
              AND s.status = 'ready'
              AND ($3::text IS NULL OR s.tier = $3)
              AND ($4::text IS NULL OR s.origin = $4)
              AND ($5::text IS NULL OR sym.kind = $5)
              AND (
                  sym.search_vec @@ websearch_to_tsquery('simple', $2)
                  OR sym.fqcn % $2
                  OR sym.simple_name % $2
                  OR lower(sym.fqcn) LIKE $6
                  OR lower(coalesce(sym.member_name, '')) LIKE $6
                  OR lower(sym.signature) LIKE $6
              )
        )
        SELECT * FROM ranked
        ORDER BY score DESC, priority DESC, fqcn ASC, member_name ASC NULLS FIRST
        LIMIT $7
        "#,
    )
    .bind(profile_id)
    .bind(q)
    .bind(tier)
    .bind(origin)
    .bind(kind)
    .bind(&like_pat)
    .bind(fetch_lim)
    .fetch_all(pool)
    .await?;

    // Determine the winning (highest priority) source_id for each FQCN present in the profile
    // when tier/origin filters are not pinning a specific lower-tier source.
    let fqcns: Vec<String> = rows
        .iter()
        .map(|r| r.fqcn.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();

    let winners = if tier.is_none() && origin.is_none() && !fqcns.is_empty() {
        resolve_winning_sources_for_fqcns(pool, profile_id, &fqcns).await?
    } else {
        HashMap::new()
    };

    let mut out = Vec::with_capacity(lim as usize);
    for row in rows {
        if let Some(&winning_source_id) = winners.get(&row.fqcn)
            && row.source_id != winning_source_id
        {
            continue;
        }
        out.push(row.into());
        if out.len() >= lim as usize {
            break;
        }
    }

    Ok(out)
}

/// For each FQCN, returns the highest-priority enabled ready source_id in the profile.
pub async fn resolve_winning_sources_for_fqcns(
    pool: &PgPool,
    profile_id: i32,
    fqcns: &[String],
) -> Result<HashMap<String, i32>> {
    if fqcns.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, i32)> = sqlx::query_as(
        r#"
        SELECT DISTINCT ON (sym.fqcn) sym.fqcn, sym.source_id
        FROM symbols sym
        JOIN profile_sources ps ON ps.source_id = sym.source_id
        JOIN sources s ON s.id = sym.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.status = 'ready'
          AND sym.member_name IS NULL
          AND sym.fqcn = ANY($2)
        ORDER BY sym.fqcn, ps.priority DESC, sym.source_id ASC
        "#,
    )
    .bind(profile_id)
    .bind(fqcns)
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().collect())
}

/// Resolve the winning type symbol (and all its member symbols) for an FQCN within a Profile.
pub async fn resolve_class_symbols(
    pool: &PgPool,
    profile_id: i32,
    fqcn: &str,
    source_origin: Option<&str>,
) -> Result<Vec<SymbolSearchHit>> {
    // First pick the single highest-priority source that defines this FQCN
    let winning_source: Option<i32> = sqlx::query_scalar(
        r#"
        SELECT sym.source_id
        FROM symbols sym
        JOIN profile_sources ps ON ps.source_id = sym.source_id
        JOIN sources s ON s.id = sym.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.status = 'ready'
          AND sym.fqcn = $2
          AND ($3::text IS NULL OR s.origin = $3)
        ORDER BY ps.priority DESC, sym.member_name NULLS FIRST, sym.source_id ASC
        LIMIT 1
        "#,
    )
    .bind(profile_id)
    .bind(fqcn)
    .bind(source_origin)
    .fetch_optional(pool)
    .await?;

    let Some(source_id) = winning_source else {
        return Ok(Vec::new());
    };

    let rows = sqlx::query_as::<_, SymbolHitRow>(
        r#"
        SELECT
            sym.id,
            sym.source_id,
            s.tier AS source_tier,
            s.origin AS source_origin,
            s.version AS source_version,
            ps.priority,
            sym.file_path,
            sym.fqcn,
            sym.simple_name,
            sym.member_name,
            sym.kind,
            sym.signature,
            sym.jvm_descriptor,
            sym.access_flags,
            sym.super_fqcn,
            sym.interfaces,
            sym.annotations,
            sym.line_start,
            sym.line_end,
            sym.javadoc,
            1.0::float8 AS score
        FROM symbols sym
        JOIN profile_sources ps ON ps.source_id = sym.source_id AND ps.profile_id = $1
        JOIN sources s ON s.id = sym.source_id
        WHERE sym.source_id = $2
          AND sym.fqcn = $3
        ORDER BY sym.member_name NULLS FIRST, sym.line_start ASC NULLS LAST, sym.id ASC
        "#,
    )
    .bind(profile_id)
    .bind(source_id)
    .bind(fqcn)
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(Into::into).collect())
}

/// Traverse superclasses and implemented interfaces (BFS, cycle-safe) within a Profile,
/// returning all ancestor FQCNs in inheritance order (not including `start_fqcn`).
pub async fn collect_ancestor_fqcns(
    pool: &PgPool,
    profile_id: i32,
    start_fqcn: &str,
    max_depth: usize,
) -> Result<Vec<String>> {
    let mut visited = HashSet::new();
    visited.insert(start_fqcn.to_string());
    let mut queue = VecDeque::new();
    queue.push_back((start_fqcn.to_string(), 0usize));
    let mut ancestors = Vec::new();

    while let Some((cur, depth)) = queue.pop_front() {
        if depth >= max_depth {
            continue;
        }
        let type_row: Option<(Option<String>, serde_json::Value)> = sqlx::query_as(
            r#"
            SELECT sym.super_fqcn, sym.interfaces
            FROM symbols sym
            JOIN profile_sources ps ON ps.source_id = sym.source_id
            JOIN sources s ON s.id = sym.source_id
            WHERE ps.profile_id = $1
              AND s.enabled = TRUE
              AND s.status = 'ready'
              AND sym.fqcn = $2
              AND sym.member_name IS NULL
            ORDER BY ps.priority DESC
            LIMIT 1
            "#,
        )
        .bind(profile_id)
        .bind(&cur)
        .fetch_optional(pool)
        .await?;

        let Some((super_fqcn, ifaces_val)) = type_row else {
            continue;
        };

        let mut nexts = Vec::new();
        if let Some(sup) = super_fqcn
            && !sup.is_empty()
            && sup != "java.lang.Object"
        {
            nexts.push(sup);
        }
        if let Some(arr) = ifaces_val.as_array() {
            for v in arr {
                if let Some(s) = v.as_str()
                    && !s.is_empty()
                {
                    nexts.push(s.to_string());
                }
            }
        }
        for n in nexts {
            if visited.insert(n.clone()) {
                ancestors.push(n.clone());
                queue.push_back((n, depth + 1));
            }
        }
    }

    Ok(ancestors)
}

/// Search `assets/` and `data/` resources across enabled ready sources in a Profile.
pub async fn search_resources(
    pool: &PgPool,
    profile_id: i32,
    query: &str,
    namespace: Option<&str>,
    category: Option<&str>,
    limit: u32,
) -> Result<Vec<ResourceSearchHit>> {
    let q = query.trim();
    let lim = limit.clamp(1, 100) as i64;
    let like_pat = format!("%{}%", q.to_ascii_lowercase());

    let rows = sqlx::query_as::<_, ResourceHitRow>(
        r#"
        SELECT
            r.id,
            r.source_id,
            s.tier AS source_tier,
            s.origin AS source_origin,
            s.version AS source_version,
            r.namespace,
            r.category,
            r.resource_path,
            r.keys
        FROM resources r
        JOIN profile_sources ps ON ps.source_id = r.source_id
        JOIN sources s ON s.id = r.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.status = 'ready'
          AND ($2::text IS NULL OR r.namespace = $2)
          AND ($3::text IS NULL OR r.category = $3)
          AND (
              $4 = ''
              OR lower(r.resource_path) LIKE $5
              OR r.resource_path % $4
              OR lower(r.keys::text) LIKE $5
          )
        ORDER BY ps.priority DESC, similarity(r.resource_path, $4) DESC, r.resource_path ASC
        LIMIT $6
        "#,
    )
    .bind(profile_id)
    .bind(namespace)
    .bind(category)
    .bind(q)
    .bind(&like_pat)
    .bind(lim)
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(Into::into).collect())
}
