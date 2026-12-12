use crate::db::{profiles, sources};
use anyhow::{Result, anyhow};
use mc_mcp_core::{
    hooks::{
        extract_mixin_hooks_from_java, parse_access_transformer, parse_access_widener,
        parse_mixin_config_json, parse_service_loader_file,
    },
    java_ast::parse_java_source,
    loader_meta::{parse_fabric_mod_json, parse_neoforge_mods_toml},
    model::{
        ExtractedHook, ExtractedResource, ExtractedSymbol, PRIORITY_WORKSPACE,
        WorkspaceSyncPayload, infer_loader_from_str,
    },
    resources::extract_resource_from_file,
};
use serde::Serialize;
use sqlx::PgPool;

#[derive(Debug, Clone, Serialize)]
pub struct WorkspaceSyncResult {
    pub source_id: i32,
    pub origin: String,
    pub upserted_files: usize,
    pub deleted_files: usize,
    pub total_symbols: i32,
}

/// Process an incremental workspace sync batch for a profile module (`common`, `fabric`, `neoforge`).
/// Re-parses strictly the modified files and replaces only their symbols/hooks/resources in Postgres.
pub async fn process_workspace_sync(
    pool: &PgPool,
    profile_slug: &str,
    payload: &WorkspaceSyncPayload,
) -> Result<WorkspaceSyncResult> {
    let profile = profiles::resolve_profile(pool, Some(profile_slug))
        .await?
        .ok_or_else(|| anyhow!("profile '{profile_slug}' not found"))?;

    let module = payload.module.trim();
    let module_name = if module.is_empty() { "common" } else { module };
    let origin = format!("{}:{}", profile.profile.slug, module_name);
    let loader = match module_name {
        "common" => "common".to_string(),
        "fabric" => "fabric".to_string(),
        "neoforge" => "neoforge".to_string(),
        other => infer_loader_from_str(other),
    };

    let source = sources::upsert_source(pool, "workspace", &origin, "local", None, "ready").await?;
    profiles::attach_source_to_profile(pool, profile.profile.id, source.id, PRIORITY_WORKSPACE)
        .await?;

    let mut affected_paths = Vec::with_capacity(payload.upserts.len() + payload.deletes.len());
    let mut upsert_tuples = Vec::with_capacity(payload.upserts.len());
    let mut new_symbols: Vec<ExtractedSymbol> = Vec::new();
    let mut new_hooks: Vec<ExtractedHook> = Vec::new();
    let mut new_resources: Vec<ExtractedResource> = Vec::new();

    for del in &payload.deletes {
        affected_paths.push(normalize_rel_path(del));
    }

    for f in &payload.upserts {
        let rel = normalize_rel_path(&f.path);
        affected_paths.push(rel.clone());
        upsert_tuples.push((rel.clone(), f.sha256.clone(), f.content.clone()));

        if rel.ends_with(".java") {
            if let Ok(parsed) = parse_java_source(&rel, &f.content) {
                new_symbols.extend(parsed.symbols);
            }
            if let Ok(mh) = extract_mixin_hooks_from_java(&rel, &f.content, &loader) {
                new_hooks.extend(mh);
            }
        } else if rel.ends_with(".accesswidener") {
            new_hooks.extend(parse_access_widener(&rel, &f.content, "fabric"));
        } else if rel.ends_with("accesstransformer.cfg") {
            new_hooks.extend(parse_access_transformer(&rel, &f.content, "neoforge"));
        } else if rel.contains("META-INF/services/") && !rel.ends_with('/') {
            new_hooks.extend(parse_service_loader_file(&rel, &f.content, &loader));
        } else if rel.ends_with("/fabric.mod.json") || rel == "fabric.mod.json" {
            if let Ok((_, h)) = parse_fabric_mod_json(&rel, &f.content) {
                new_hooks.extend(h);
            }
        } else if rel.ends_with("META-INF/neoforge.mods.toml") {
            if let Ok((_, h)) = parse_neoforge_mods_toml(&rel, &f.content) {
                new_hooks.extend(h);
            }
        } else if rel.ends_with(".mixins.json") {
            new_hooks.extend(parse_mixin_config_json(&rel, &f.content, &loader));
        }

        if rel.contains("assets/") || rel.contains("data/") {
            let content_opt = if rel.ends_with(".json") {
                Some(f.content.as_str())
            } else {
                None
            };
            if let Some(res) = extract_resource_from_file(&rel, content_opt) {
                new_resources.push(res);
            }
        }
    }

    let deletes_norm: Vec<String> = payload
        .deletes
        .iter()
        .map(|d| normalize_rel_path(d))
        .collect();

    let total_symbols = sources::apply_workspace_file_delta(
        pool,
        source.id,
        &upsert_tuples,
        &deletes_norm,
        &affected_paths,
        &new_symbols,
        &new_hooks,
        &new_resources,
    )
    .await?;

    Ok(WorkspaceSyncResult {
        source_id: source.id,
        origin,
        upserted_files: payload.upserts.len(),
        deleted_files: payload.deletes.len(),
        total_symbols,
    })
}

fn normalize_rel_path(p: &str) -> String {
    p.replace('\\', "/").trim_start_matches("./").to_string()
}
