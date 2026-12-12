use anyhow::Result;
use mc_mcp_core::model::{KnotConfig, KnotImplRef, KnotIssue, KnotReport, KnotServiceBinding};
use sqlx::{FromRow, PgPool};
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, FromRow)]
struct KnotHookRow {
    hook_kind: String,
    loader: String,
    file_path: String,
    target_fqcn: String,
    target_member: Option<String>,
    metadata: serde_json::Value,
    source_tier: String,
    source_origin: String,
    source_version: String,
}

#[derive(Debug, FromRow)]
struct AnnotatedSymRow {
    fqcn: String,
    file_path: String,
    annotations: serde_json::Value,
    source_tier: String,
    source_origin: String,
    source_version: String,
}

/// Aggregate Knot ServiceLoader bindings, platform-annotated classes, loader entrypoints,
/// and compute Fabric / NeoForge parity diagnostics for the active Profile.
pub async fn resolve_knot_modules(
    pool: &PgPool,
    profile_id: i32,
    profile_slug: &str,
    knot_config_json: &serde_json::Value,
    service_fqcn_filter: Option<&str>,
    loader_filter: Option<&str>,
) -> Result<KnotReport> {
    let knot_cfg: KnotConfig =
        serde_json::from_value(knot_config_json.clone()).unwrap_or_default();

    let hook_rows = sqlx::query_as::<_, KnotHookRow>(
        r#"
        SELECT h.hook_kind, h.loader, h.file_path, h.target_fqcn, h.target_member, h.metadata,
               s.tier AS source_tier, s.origin AS source_origin, s.version AS source_version
        FROM hooks h
        JOIN profile_sources ps ON ps.source_id = h.source_id
        JOIN sources s ON s.id = h.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.status = 'ready'
          AND h.hook_kind IN ('service_loader', 'loader_entrypoint', 'access_widener', 'access_transformer')
        ORDER BY h.target_fqcn ASC, h.loader ASC
        "#,
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;

    // Collect known resource/config file paths across workspace_files & hooks for missing-ref checks
    let ws_paths: Vec<String> = sqlx::query_scalar(
        r#"
        SELECT wf.relative_path
        FROM workspace_files wf
        JOIN profile_sources ps ON ps.source_id = wf.source_id
        JOIN sources s ON s.id = wf.source_id
        WHERE ps.profile_id = $1 AND s.enabled = TRUE
        "#,
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;

    let mut known_hook_files: HashSet<String> = ws_paths.into_iter().collect();
    for h in &hook_rows {
        known_hook_files.insert(h.file_path.clone());
    }

    let mut service_map: BTreeMap<String, KnotServiceBinding> = BTreeMap::new();
    let mut entrypoints: Vec<KnotImplRef> = Vec::new();
    let mut issues: Vec<KnotIssue> = Vec::new();

    for h in &hook_rows {
        let source_tag = format!("{}:{}@{}", h.source_tier, h.source_origin, h.source_version);
        if h.hook_kind == "service_loader" {
            if let Some(sf) = service_fqcn_filter
                && !h.target_fqcn.eq_ignore_ascii_case(sf)
            {
                continue;
            }
            if let Some(lf) = loader_filter
                && h.loader != lf
            {
                continue;
            }
            let impl_fqcn = h.target_member.clone().unwrap_or_default();
            let impl_ref = KnotImplRef {
                impl_fqcn,
                loader: h.loader.clone(),
                source_tag,
                file_path: h.file_path.clone(),
                via: "META-INF/services".to_string(),
            };
            let entry = service_map
                .entry(h.target_fqcn.clone())
                .or_insert_with(|| KnotServiceBinding {
                    service_fqcn: h.target_fqcn.clone(),
                    common_declared: false,
                    fabric_impls: Vec::new(),
                    neoforge_impls: Vec::new(),
                    common_impls: Vec::new(),
                    parity_ok: true,
                    missing_loaders: Vec::new(),
                });
            match h.loader.as_str() {
                "fabric" => entry.fabric_impls.push(impl_ref),
                "neoforge" => entry.neoforge_impls.push(impl_ref),
                _ => entry.common_impls.push(impl_ref),
            }
        } else if h.hook_kind == "loader_entrypoint" {
            let meta_kind = h
                .metadata
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            match meta_kind {
                "fabric_entrypoint" | "neoforge_mod" => {
                    if loader_filter.is_none() || loader_filter == Some(h.loader.as_str()) {
                        entrypoints.push(KnotImplRef {
                            impl_fqcn: h.target_fqcn.clone(),
                            loader: h.loader.clone(),
                            source_tag,
                            file_path: h.file_path.clone(),
                            via: h
                                .target_member
                                .clone()
                                .unwrap_or_else(|| meta_kind.to_string()),
                        });
                    }
                }
                "fabric_access_widener_ref"
                | "fabric_mixin_ref"
                | "neoforge_mixin_ref"
                | "neoforge_at_ref" => {
                    if let Some(ref_file) = h.metadata.get("ref_file").and_then(|v| v.as_str()) {
                        let exists = known_hook_files
                            .iter()
                            .any(|p| p == ref_file || p.ends_with(&format!("/{ref_file}")));
                        if !exists {
                            issues.push(KnotIssue {
                                severity: "warning".to_string(),
                                loader: h.loader.clone(),
                                message: format!(
                                    "Referenced config '{}' declared in '{}' was not found or has no indexed entries",
                                    ref_file, h.file_path
                                ),
                                file_path: h.file_path.clone(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Check whether each service interface is declared in a common/workspace/maven symbol
    for (svc_fqcn, binding) in &mut service_map {
        let declared: bool = sqlx::query_scalar(
            r#"
            SELECT EXISTS(
                SELECT 1
                FROM symbols sym
                JOIN profile_sources ps ON ps.source_id = sym.source_id
                JOIN sources s ON s.id = sym.source_id
                WHERE ps.profile_id = $1
                  AND s.enabled = TRUE
                  AND sym.fqcn = $2
                  AND sym.member_name IS NULL
            )
            "#,
        )
        .bind(profile_id)
        .bind(svc_fqcn)
        .fetch_one(pool)
        .await?;
        binding.common_declared = declared;

        if loader_filter.is_none() {
            if binding.fabric_impls.is_empty() {
                binding.missing_loaders.push("fabric".to_string());
            }
            if binding.neoforge_impls.is_empty() {
                binding.missing_loaders.push("neoforge".to_string());
            }
            if !binding.missing_loaders.is_empty() {
                binding.parity_ok = false;
                issues.push(KnotIssue {
                    severity: "error".to_string(),
                    loader: binding.missing_loaders.join(","),
                    message: format!(
                        "Service '{}' is missing ServiceLoader binding(s) for: {}",
                        svc_fqcn,
                        binding.missing_loaders.join(", ")
                    ),
                    file_path: format!("META-INF/services/{svc_fqcn}"),
                });
            }
        }
    }

    // Collect symbols annotated with profiles.knot_config.platform_annotations
    let mut platform_annotated: Vec<KnotImplRef> = Vec::new();
    if !knot_cfg.platform_annotations.is_empty() {
        let ann_rows = sqlx::query_as::<_, AnnotatedSymRow>(
            r#"
            SELECT sym.fqcn, sym.file_path, sym.annotations,
                   s.tier AS source_tier, s.origin AS source_origin, s.version AS source_version
            FROM symbols sym
            JOIN profile_sources ps ON ps.source_id = sym.source_id
            JOIN sources s ON s.id = sym.source_id
            WHERE ps.profile_id = $1
              AND s.enabled = TRUE
              AND sym.member_name IS NULL
              AND jsonb_array_length(sym.annotations) > 0
            "#,
        )
        .bind(profile_id)
        .fetch_all(pool)
        .await?;

        for row in ann_rows {
            let anns: Vec<String> = serde_json::from_value(row.annotations).unwrap_or_default();
            for target_ann in &knot_cfg.platform_annotations {
                if anns.iter().any(|a| a.contains(target_ann)) {
                    let loader = mc_mcp_core::model::infer_loader_from_str(&row.source_origin);
                    if loader_filter.is_none() || loader_filter == Some(loader.as_str()) {
                        platform_annotated.push(KnotImplRef {
                            impl_fqcn: row.fqcn.clone(),
                            loader,
                            source_tag: format!(
                                "{}:{}@{}",
                                row.source_tier, row.source_origin, row.source_version
                            ),
                            file_path: row.file_path.clone(),
                            via: format!("@{target_ann}"),
                        });
                    }
                    break;
                }
            }
        }
    }

    Ok(KnotReport {
        profile_slug: profile_slug.to_string(),
        services: service_map.into_values().collect(),
        entrypoints,
        platform_annotated,
        issues,
    })
}
