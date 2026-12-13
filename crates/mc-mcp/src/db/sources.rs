use anyhow::Result;
use chrono::{DateTime, Utc};
use mc_mcp_core::model::{
    ExtractedHook, ExtractedResource, ExtractedSymbol, RepositoryRecord, SourceRecord,
};
use sqlx::{FromRow, PgPool, QueryBuilder};
use std::collections::HashMap;

const SYMBOL_BATCH_SIZE: usize = 2000;
const HOOK_BATCH_SIZE: usize = 1000;
const RESOURCE_BATCH_SIZE: usize = 1000;

#[derive(Debug, FromRow)]
struct RepoRow {
    id: i32,
    name: String,
    base_url: String,
    repository_path: String,
    repo_type: String,
    auto_index_groups: serde_json::Value,
    auth_header: Option<String>,
    created_at: DateTime<Utc>,
}

impl From<RepoRow> for RepositoryRecord {
    fn from(r: RepoRow) -> Self {
        let has_auth = r.auth_header.as_ref().is_some_and(|s| !s.is_empty());
        Self {
            id: r.id,
            name: r.name,
            base_url: r.base_url,
            repository_path: r.repository_path,
            repo_type: r.repo_type,
            auto_index_groups: r.auto_index_groups,
            auth_header: r.auth_header,
            has_auth,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, FromRow)]
struct SourceRow {
    id: i32,
    tier: String,
    origin: String,
    version: String,
    repository_id: Option<i32>,
    status: String,
    enabled: bool,
    sha256: String,
    sources_jar_path: Option<String>,
    binary_jar_path: Option<String>,
    symbol_count: i32,
    error_message: Option<String>,
    indexed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
}

impl From<SourceRow> for SourceRecord {
    fn from(r: SourceRow) -> Self {
        Self {
            id: r.id,
            tier: r.tier,
            origin: r.origin,
            version: r.version,
            repository_id: r.repository_id,
            status: r.status,
            enabled: r.enabled,
            sha256: r.sha256,
            sources_jar_path: r.sources_jar_path,
            binary_jar_path: r.binary_jar_path,
            symbol_count: r.symbol_count,
            error_message: r.error_message,
            indexed_at: r.indexed_at,
            created_at: r.created_at,
        }
    }
}

pub async fn list_repositories(pool: &PgPool) -> Result<Vec<RepositoryRecord>> {
    let rows = sqlx::query_as::<_, RepoRow>(
        r#"
        SELECT id, name, base_url, repository_path, repo_type, auto_index_groups, auth_header, created_at
        FROM repositories
        ORDER BY name ASC
        "#,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn get_repository_by_name(pool: &PgPool, name: &str) -> Result<Option<RepositoryRecord>> {
    let row = sqlx::query_as::<_, RepoRow>(
        r#"
        SELECT id, name, base_url, repository_path, repo_type, auto_index_groups, auth_header, created_at
        FROM repositories
        WHERE name = $1
        "#,
    )
    .bind(name)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn create_repository(
    pool: &PgPool,
    name: &str,
    base_url: &str,
    repository_path: &str,
    repo_type: &str,
    auto_index_groups: &serde_json::Value,
    auth_header: Option<&str>,
) -> Result<RepositoryRecord> {
    let row = sqlx::query_as::<_, RepoRow>(
        r#"
        INSERT INTO repositories (name, base_url, repository_path, repo_type, auto_index_groups, auth_header)
        VALUES ($1, $2, $3, $4, $5, $6)
        RETURNING id, name, base_url, repository_path, repo_type, auto_index_groups, auth_header, created_at
        "#,
    )
    .bind(name)
    .bind(base_url.trim_end_matches('/'))
    .bind(repository_path.trim_matches('/'))
    .bind(repo_type)
    .bind(auto_index_groups)
    .bind(auth_header)
    .fetch_one(pool)
    .await?;
    Ok(row.into())
}

pub async fn delete_repository(pool: &PgPool, id: i32) -> Result<bool> {
    let res = sqlx::query("DELETE FROM repositories WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn list_sources(pool: &PgPool, tier_filter: Option<&str>) -> Result<Vec<SourceRecord>> {
    let rows = if let Some(tier) = tier_filter {
        sqlx::query_as::<_, SourceRow>(
            r#"
            SELECT id, tier, origin, version, repository_id, status, enabled, sha256,
                   sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
            FROM sources
            WHERE tier = $1
            ORDER BY origin ASC, version DESC
            "#,
        )
        .bind(tier)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, SourceRow>(
            r#"
            SELECT id, tier, origin, version, repository_id, status, enabled, sha256,
                   sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
            FROM sources
            ORDER BY CASE tier WHEN 'workspace' THEN 1 WHEN 'maven' THEN 2 ELSE 3 END, origin ASC, version DESC
            "#,
        )
        .fetch_all(pool)
        .await?
    };
    Ok(rows.into_iter().map(Into::into).collect())
}

pub async fn get_source_by_id(pool: &PgPool, id: i32) -> Result<Option<SourceRecord>> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        SELECT id, tier, origin, version, repository_id, status, enabled, sha256,
               sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        FROM sources
        WHERE id = $1
        "#,
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn get_source_by_key(
    pool: &PgPool,
    tier: &str,
    origin: &str,
    version: &str,
) -> Result<Option<SourceRecord>> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        SELECT id, tier, origin, version, repository_id, status, enabled, sha256,
               sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        FROM sources
        WHERE tier = $1 AND origin = $2 AND version = $3
        "#,
    )
    .bind(tier)
    .bind(origin)
    .bind(version)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn find_source_by_origin_version(
    pool: &PgPool,
    origin: &str,
    version: &str,
) -> Result<Option<SourceRecord>> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        SELECT id, tier, origin, version, repository_id, status, enabled, sha256,
               sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        FROM sources
        WHERE origin = $1 AND version = $2
        ORDER BY CASE tier WHEN 'workspace' THEN 1 WHEN 'maven' THEN 2 ELSE 3 END
        LIMIT 1
        "#,
    )
    .bind(origin)
    .bind(version)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn upsert_source(
    pool: &PgPool,
    tier: &str,
    origin: &str,
    version: &str,
    repository_id: Option<i32>,
    status: &str,
) -> Result<SourceRecord> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        INSERT INTO sources (tier, origin, version, repository_id, status)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT (tier, origin, version) DO UPDATE
        SET repository_id = COALESCE(EXCLUDED.repository_id, sources.repository_id),
            status = EXCLUDED.status,
            error_message = NULL
        RETURNING id, tier, origin, version, repository_id, status, enabled, sha256,
                  sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        "#,
    )
    .bind(tier)
    .bind(origin)
    .bind(version)
    .bind(repository_id)
    .bind(status)
    .fetch_one(pool)
    .await?;
    Ok(row.into())
}

pub async fn mark_source_ready(
    pool: &PgPool,
    source_id: i32,
    sha256: &str,
    sources_jar_path: Option<&str>,
    binary_jar_path: Option<&str>,
    symbol_count: i32,
) -> Result<SourceRecord> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        UPDATE sources
        SET status = 'ready',
            sha256 = $2,
            sources_jar_path = COALESCE($3, sources_jar_path),
            binary_jar_path = COALESCE($4, binary_jar_path),
            symbol_count = $5,
            error_message = NULL,
            indexed_at = NOW()
        WHERE id = $1
        RETURNING id, tier, origin, version, repository_id, status, enabled, sha256,
                  sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        "#,
    )
    .bind(source_id)
    .bind(sha256)
    .bind(sources_jar_path)
    .bind(binary_jar_path)
    .bind(symbol_count)
    .fetch_one(pool)
    .await?;
    Ok(row.into())
}

pub async fn mark_source_failed(pool: &PgPool, source_id: i32, error_message: &str) -> Result<()> {
    sqlx::query(
        "UPDATE sources SET status = 'failed', error_message = $2 WHERE id = $1",
    )
    .bind(source_id)
    .bind(error_message)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn mark_indexing_source_failed_by_key(
    pool: &PgPool,
    tier: &str,
    origin: &str,
    version: &str,
    error_message: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE sources SET status = 'failed', error_message = $4 WHERE tier = $1 AND origin = $2 AND version = $3 AND status = 'indexing'",
    )
    .bind(tier)
    .bind(origin)
    .bind(version)
    .bind(error_message)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn reset_stale_indexing_sources(
    pool: &PgPool,
    exclude_keys: &[(String, String, String)],
    error_message: &str,
) -> Result<u64> {
    let rows = sqlx::query_as::<_, (i32, String, String, String)>(
        "SELECT id, tier, origin, version FROM sources WHERE status = 'indexing'",
    )
    .fetch_all(pool)
    .await?;

    let mut count = 0u64;
    for (id, tier, origin, version) in rows {
        let is_resuming = exclude_keys
            .iter()
            .any(|(t, o, v)| t == &tier && o == &origin && v == &version);
        if !is_resuming {
            mark_source_failed(pool, id, error_message).await?;
            count += 1;
        }
    }
    Ok(count)
}

pub async fn set_source_enabled(
    pool: &PgPool,
    source_id: i32,
    enabled: bool,
) -> Result<Option<SourceRecord>> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        UPDATE sources SET enabled = $2 WHERE id = $1
        RETURNING id, tier, origin, version, repository_id, status, enabled, sha256,
                  sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        "#,
    )
    .bind(source_id)
    .bind(enabled)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

pub async fn delete_source(pool: &PgPool, source_id: i32) -> Result<Option<SourceRecord>> {
    let row = sqlx::query_as::<_, SourceRow>(
        r#"
        DELETE FROM sources WHERE id = $1
        RETURNING id, tier, origin, version, repository_id, status, enabled, sha256,
                  sources_jar_path, binary_jar_path, symbol_count, error_message, indexed_at, created_at
        "#,
    )
    .bind(source_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(Into::into))
}

/// Replace all symbols, hooks, and resources for a source inside a single transaction,
/// inserting symbols in chunks of 2,000 rows.
pub async fn replace_source_index(
    pool: &PgPool,
    source_id: i32,
    symbols: &[ExtractedSymbol],
    hooks: &[ExtractedHook],
    resources: &[ExtractedResource],
) -> Result<i32> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM symbols WHERE source_id = $1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM hooks WHERE source_id = $1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM resources WHERE source_id = $1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;

    insert_symbols_tx(&mut tx, source_id, symbols).await?;
    insert_hooks_tx(&mut tx, source_id, hooks).await?;
    insert_resources_tx(&mut tx, source_id, resources).await?;

    tx.commit().await?;
    Ok(symbols.len() as i32)
}

/// Replace only symbols for a source (used for Pass 1 bytecode persistence).
pub async fn replace_source_symbols(
    pool: &PgPool,
    source_id: i32,
    symbols: &[ExtractedSymbol],
) -> Result<i32> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM symbols WHERE source_id = $1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    insert_symbols_tx(&mut tx, source_id, symbols).await?;
    tx.commit().await?;
    Ok(symbols.len() as i32)
}

pub async fn replace_source_resources(
    pool: &PgPool,
    source_id: i32,
    resources: &[ExtractedResource],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM resources WHERE source_id = $1")
        .bind(source_id)
        .execute(&mut *tx)
        .await?;
    insert_resources_tx(&mut tx, source_id, resources).await?;
    tx.commit().await?;
    Ok(())
}

/// Appends a batch of symbols, hooks, and resources for a source (used by remote workers).
/// When `reset` is true, existing rows for `source_id` are cleared atomically first.
pub async fn ingest_source_batch(
    pool: &PgPool,
    source_id: i32,
    reset: bool,
    symbols: &[ExtractedSymbol],
    hooks: &[ExtractedHook],
    resources: &[ExtractedResource],
) -> Result<()> {
    let mut tx = pool.begin().await?;
    if reset {
        sqlx::query("DELETE FROM symbols WHERE source_id = $1")
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM hooks WHERE source_id = $1")
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM resources WHERE source_id = $1")
            .bind(source_id)
            .execute(&mut *tx)
            .await?;
    }
    insert_symbols_tx(&mut tx, source_id, symbols).await?;
    insert_hooks_tx(&mut tx, source_id, hooks).await?;
    insert_resources_tx(&mut tx, source_id, resources).await?;
    tx.commit().await?;
    Ok(())
}

/// Merge AST-extracted symbols into bytecode-extracted symbols in memory before persisting
/// (or used after Pass 2 decompilation so `jvm_descriptor` and `access_flags` from bytecode
/// are preserved alongside `file_path`, `line_start`, `line_end`, `signature`, `annotations`, and `javadoc`).
pub fn merge_bytecode_and_ast_symbols(
    bytecode_symbols: Vec<ExtractedSymbol>,
    ast_symbols: Vec<ExtractedSymbol>,
) -> Vec<ExtractedSymbol> {
    if bytecode_symbols.is_empty() {
        return ast_symbols;
    }
    if ast_symbols.is_empty() {
        return bytecode_symbols;
    }

    // Group AST symbols by (fqcn, member_name, kind)
    let mut ast_map: HashMap<(String, Option<String>, String), Vec<ExtractedSymbol>> =
        HashMap::new();
    for sym in ast_symbols {
        ast_map
            .entry((sym.fqcn.clone(), sym.member_name.clone(), sym.kind.clone()))
            .or_default()
            .push(sym);
    }

    let mut merged = Vec::with_capacity(bytecode_symbols.len());
    for mut bc in bytecode_symbols {
        let key = (bc.fqcn.clone(), bc.member_name.clone(), bc.kind.clone());
        if let Some(candidates) = ast_map.get_mut(&key) {
            // If overloaded methods exist, match parameter count from JVM descriptor if possible
            let best_idx = pick_best_ast_match(&bc, candidates);
            if let Some(idx) = best_idx {
                let ast = candidates.remove(idx);
                bc.file_path = ast.file_path;
                bc.line_start = ast.line_start;
                bc.line_end = ast.line_end;
                bc.signature = ast.signature;
                if !ast.annotations.is_empty() {
                    bc.annotations = ast.annotations;
                }
                if ast.javadoc.is_some() {
                    bc.javadoc = ast.javadoc;
                }
            }
        }
        merged.push(bc);
    }

    // Append any remaining AST-only symbols (e.g. package-info or source-only types)
    for (_, rem) in ast_map {
        for sym in rem {
            if sym.member_name.is_none() {
                merged.push(sym);
            }
        }
    }

    merged
}

fn pick_best_ast_match(bc: &ExtractedSymbol, candidates: &[ExtractedSymbol]) -> Option<usize> {
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return Some(0);
    }
    // Match parameter arity for methods/constructors
    if let Some(desc) = &bc.jvm_descriptor
        && let Some((params, _)) = mc_mcp_core::bytecode::decode_method_descriptor(desc)
    {
        let arity = params.len();
        for (i, c) in candidates.iter().enumerate() {
            if count_signature_params(&c.signature) == arity {
                return Some(i);
            }
        }
    }
    Some(0)
}

fn count_signature_params(sig: &str) -> usize {
    let Some(open) = sig.find('(') else {
        return 0;
    };
    let Some(close) = sig.rfind(')') else {
        return 0;
    };
    if close <= open + 1 {
        return 0;
    }
    let inside = sig[open + 1..close].trim();
    if inside.is_empty() {
        return 0;
    }
    let mut depth = 0usize;
    let mut commas = 0usize;
    for ch in inside.chars() {
        match ch {
            '<' | '(' => depth += 1,
            '>' | ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => commas += 1,
            _ => {}
        }
    }
    commas + 1
}

/// Incremental update for workspace files: deletes old symbols/hooks/resources strictly
/// for `modified_paths` and inserts the freshly extracted ones.
pub async fn apply_workspace_file_delta(
    pool: &PgPool,
    source_id: i32,
    upserts: &[(String, String, String)], // (relative_path, sha256, content)
    deletes: &[String],
    affected_paths: &[String],
    new_symbols: &[ExtractedSymbol],
    new_hooks: &[ExtractedHook],
    new_resources: &[ExtractedResource],
) -> Result<i32> {
    let mut tx = pool.begin().await?;

    for path in deletes {
        sqlx::query("DELETE FROM workspace_files WHERE source_id = $1 AND relative_path = $2")
            .bind(source_id)
            .bind(path)
            .execute(&mut *tx)
            .await?;
    }

    for (path, sha256, content) in upserts {
        sqlx::query(
            r#"
            INSERT INTO workspace_files (source_id, relative_path, sha256, content, updated_at)
            VALUES ($1, $2, $3, $4, NOW())
            ON CONFLICT (source_id, relative_path) DO UPDATE
            SET sha256 = EXCLUDED.sha256,
                content = EXCLUDED.content,
                updated_at = NOW()
            "#,
        )
        .bind(source_id)
        .bind(path)
        .bind(sha256)
        .bind(content)
        .execute(&mut *tx)
        .await?;
    }

    if !affected_paths.is_empty() {
        sqlx::query("DELETE FROM symbols WHERE source_id = $1 AND file_path = ANY($2)")
            .bind(source_id)
            .bind(affected_paths)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM hooks WHERE source_id = $1 AND file_path = ANY($2)")
            .bind(source_id)
            .bind(affected_paths)
            .execute(&mut *tx)
            .await?;
        // For resources, match either full path or relative assets/... / data/... suffix
        for p in affected_paths {
            let norm = p.replace('\\', "/");
            let res_path = norm
                .find("assets/")
                .map(|i| &norm[i..])
                .or_else(|| norm.find("data/").map(|i| &norm[i..]))
                .unwrap_or(&norm);
            sqlx::query("DELETE FROM resources WHERE source_id = $1 AND resource_path = $2")
                .bind(source_id)
                .bind(res_path)
                .execute(&mut *tx)
                .await?;
        }
    }

    insert_symbols_tx(&mut tx, source_id, new_symbols).await?;
    insert_hooks_tx(&mut tx, source_id, new_hooks).await?;
    insert_resources_tx(&mut tx, source_id, new_resources).await?;

    let total_symbols: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM symbols WHERE source_id = $1")
            .bind(source_id)
            .fetch_one(&mut *tx)
            .await?;

    sqlx::query(
        "UPDATE sources SET status = 'ready', symbol_count = $2, indexed_at = NOW() WHERE id = $1",
    )
    .bind(source_id)
    .bind(total_symbols as i32)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(total_symbols as i32)
}

pub async fn get_workspace_manifest(
    pool: &PgPool,
    profile_id: i32,
) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        r#"
        SELECT wf.relative_path, wf.sha256
        FROM workspace_files wf
        JOIN profile_sources ps ON ps.source_id = wf.source_id
        JOIN sources s ON s.id = wf.source_id
        WHERE ps.profile_id = $1 AND s.tier = 'workspace'
        "#,
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn get_workspace_file_content(
    pool: &PgPool,
    source_id: i32,
    relative_path: &str,
) -> Result<Option<String>> {
    let content: Option<String> = sqlx::query_scalar(
        "SELECT content FROM workspace_files WHERE source_id = $1 AND relative_path = $2",
    )
    .bind(source_id)
    .bind(relative_path)
    .fetch_optional(pool)
    .await?;
    Ok(content)
}

async fn insert_symbols_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    source_id: i32,
    symbols: &[ExtractedSymbol],
) -> Result<()> {
    for chunk in symbols.chunks(SYMBOL_BATCH_SIZE) {
        if chunk.is_empty() {
            continue;
        }
        let mut qb = QueryBuilder::new(
            "INSERT INTO symbols (source_id, file_path, fqcn, simple_name, member_name, kind, signature, jvm_descriptor, access_flags, super_fqcn, interfaces, annotations, line_start, line_end, javadoc) ",
        );
        qb.push_values(chunk, |mut b, sym| {
            let ifaces = serde_json::to_value(&sym.interfaces).unwrap_or_else(|_| serde_json::json!([]));
            let anns = serde_json::to_value(&sym.annotations).unwrap_or_else(|_| serde_json::json!([]));
            b.push_bind(source_id)
                .push_bind(&sym.file_path)
                .push_bind(&sym.fqcn)
                .push_bind(&sym.simple_name)
                .push_bind(&sym.member_name)
                .push_bind(&sym.kind)
                .push_bind(&sym.signature)
                .push_bind(&sym.jvm_descriptor)
                .push_bind(sym.access_flags)
                .push_bind(&sym.super_fqcn)
                .push_bind(ifaces)
                .push_bind(anns)
                .push_bind(sym.line_start)
                .push_bind(sym.line_end)
                .push_bind(&sym.javadoc);
        });
        qb.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn insert_hooks_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    source_id: i32,
    hooks: &[ExtractedHook],
) -> Result<()> {
    for chunk in hooks.chunks(HOOK_BATCH_SIZE) {
        if chunk.is_empty() {
            continue;
        }
        let mut qb = QueryBuilder::new(
            "INSERT INTO hooks (source_id, hook_kind, loader, file_path, line, target_fqcn, target_member, target_descriptor, raw_spec, metadata) ",
        );
        qb.push_values(chunk, |mut b, h| {
            b.push_bind(source_id)
                .push_bind(&h.hook_kind)
                .push_bind(&h.loader)
                .push_bind(&h.file_path)
                .push_bind(h.line)
                .push_bind(&h.target_fqcn)
                .push_bind(&h.target_member)
                .push_bind(&h.target_descriptor)
                .push_bind(&h.raw_spec)
                .push_bind(&h.metadata);
        });
        qb.build().execute(&mut **tx).await?;
    }
    Ok(())
}

async fn insert_resources_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    source_id: i32,
    resources: &[ExtractedResource],
) -> Result<()> {
    for chunk in resources.chunks(RESOURCE_BATCH_SIZE) {
        if chunk.is_empty() {
            continue;
        }
        let mut qb = QueryBuilder::new(
            "INSERT INTO resources (source_id, namespace, category, resource_path, keys) ",
        );
        qb.push_values(chunk, |mut b, r| {
            let keys = serde_json::to_value(&r.keys).unwrap_or_else(|_| serde_json::json!([]));
            b.push_bind(source_id)
                .push_bind(&r.namespace)
                .push_bind(&r.category)
                .push_bind(&r.resource_path)
                .push_bind(keys);
        });
        qb.build().execute(&mut **tx).await?;
    }
    Ok(())
}
