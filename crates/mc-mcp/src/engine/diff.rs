use crate::db::sources;
use anyhow::{Result, anyhow};
use mc_mcp_core::model::{DiffImpactItem, DiffMemberChange, DiffReport, visibility_label};
use sqlx::{FromRow, PgPool};
use std::collections::{HashMap, HashSet};

#[derive(Debug, FromRow)]
struct DiffSymRow {
    fqcn: String,
    member_name: Option<String>,
    kind: String,
    jvm_descriptor: Option<String>,
    access_flags: Option<i32>,
}

#[derive(Debug, FromRow)]
struct ImpactHookRow {
    hook_kind: String,
    file_path: String,
    line: i32,
    target_fqcn: String,
    target_member: Option<String>,
    target_descriptor: Option<String>,
}

/// Compare indexed symbols between two versions of `origin` (`"minecraft"` or `group:artifact`),
/// optionally filtered by `package_filter`, and cross-reference breaking changes against
/// the active Profile's hooks and workspace files.
pub async fn diff_source_versions(
    pool: &PgPool,
    profile_id: Option<i32>,
    origin: &str,
    from_version: &str,
    to_version: &str,
    package_filter: Option<&str>,
    check_profile_impact: bool,
) -> Result<DiffReport> {
    let from_src = sources::find_source_by_origin_version(pool, origin, from_version)
        .await?
        .ok_or_else(|| anyhow!("source '{origin}' version '{from_version}' is not indexed"))?;
    let to_src = sources::find_source_by_origin_version(pool, origin, to_version)
        .await?
        .ok_or_else(|| anyhow!("source '{origin}' version '{to_version}' is not indexed"))?;

    let from_rows = fetch_diff_symbols(pool, from_src.id, package_filter).await?;
    let to_rows = fetch_diff_symbols(pool, to_src.id, package_filter).await?;

    let mut from_types: HashMap<String, Option<i32>> = HashMap::new();
    let mut to_types: HashMap<String, Option<i32>> = HashMap::new();

    // Keyed by (fqcn, member_name, kind) -> Vec<(descriptor, access_flags)>
    let mut from_members: HashMap<(String, String, String), Vec<(Option<String>, Option<i32>)>> =
        HashMap::new();
    let mut to_members: HashMap<(String, String, String), Vec<(Option<String>, Option<i32>)>> =
        HashMap::new();

    for r in from_rows {
        if let Some(m) = r.member_name {
            from_members
                .entry((r.fqcn, m, r.kind))
                .or_default()
                .push((r.jvm_descriptor, r.access_flags));
        } else {
            from_types.insert(r.fqcn, r.access_flags);
        }
    }

    for r in to_rows {
        if let Some(m) = r.member_name {
            to_members
                .entry((r.fqcn, m, r.kind))
                .or_default()
                .push((r.jvm_descriptor, r.access_flags));
        } else {
            to_types.insert(r.fqcn, r.access_flags);
        }
    }

    let mut removed_types: Vec<String> = from_types
        .keys()
        .filter(|k| !to_types.contains_key(*k))
        .cloned()
        .collect();
    removed_types.sort();

    let mut added_types: Vec<String> = to_types
        .keys()
        .filter(|k| !from_types.contains_key(*k))
        .cloned()
        .collect();
    added_types.sort();

    let mut removed_members = Vec::new();
    let mut changed_descriptors = Vec::new();
    let mut changed_visibility = Vec::new();

    // Type-level visibility changes
    for (fqcn, old_flags) in &from_types {
        if let Some(new_flags) = to_types.get(fqcn) {
            let old_vis = visibility_label(*old_flags);
            let new_vis = visibility_label(*new_flags);
            if old_vis != new_vis {
                changed_visibility.push(DiffMemberChange {
                    fqcn: fqcn.clone(),
                    member_name: "<type>".to_string(),
                    kind: "type".to_string(),
                    old_descriptor: None,
                    new_descriptor: None,
                    old_visibility: Some(old_vis),
                    new_visibility: Some(new_vis),
                });
            }
        }
    }

    // Member-level diff on types still present in `to`
    for ((fqcn, member_name, kind), old_overloads) in &from_members {
        if !to_types.contains_key(fqcn) {
            continue; // Already reported under removed_types
        }
        let Some(new_overloads) = to_members.get(&(fqcn.clone(), member_name.clone(), kind.clone()))
        else {
            for (old_desc, old_flags) in old_overloads {
                removed_members.push(DiffMemberChange {
                    fqcn: fqcn.clone(),
                    member_name: member_name.clone(),
                    kind: kind.clone(),
                    old_descriptor: old_desc.clone(),
                    new_descriptor: None,
                    old_visibility: Some(visibility_label(*old_flags)),
                    new_visibility: None,
                });
            }
            continue;
        };

        for (old_desc, old_flags) in old_overloads {
            if let Some((_, new_flags)) = new_overloads.iter().find(|(nd, _)| nd == old_desc) {
                let old_vis = visibility_label(*old_flags);
                let new_vis = visibility_label(*new_flags);
                if old_vis != new_vis {
                    changed_visibility.push(DiffMemberChange {
                        fqcn: fqcn.clone(),
                        member_name: member_name.clone(),
                        kind: kind.clone(),
                        old_descriptor: old_desc.clone(),
                        new_descriptor: old_desc.clone(),
                        old_visibility: Some(old_vis),
                        new_visibility: Some(new_vis),
                    });
                }
            } else {
                let new_desc = new_overloads.first().and_then(|(d, _)| d.clone());
                changed_descriptors.push(DiffMemberChange {
                    fqcn: fqcn.clone(),
                    member_name: member_name.clone(),
                    kind: kind.clone(),
                    old_descriptor: old_desc.clone(),
                    new_descriptor: new_desc,
                    old_visibility: Some(visibility_label(*old_flags)),
                    new_visibility: new_overloads
                        .first()
                        .map(|(_, f)| visibility_label(*f)),
                });
            }
        }
    }

    let mut profile_impacts = Vec::new();
    if check_profile_impact && let Some(pid) = profile_id {
        profile_impacts = compute_profile_impacts(
            pool,
            pid,
            &removed_types,
            &removed_members,
            &changed_descriptors,
            &changed_visibility,
        )
        .await?;
    }

    Ok(DiffReport {
        origin: origin.to_string(),
        from_version: from_version.to_string(),
        to_version: to_version.to_string(),
        package_filter: package_filter.map(|s| s.to_string()),
        removed_types,
        added_types,
        removed_members,
        changed_descriptors,
        changed_visibility,
        profile_impacts,
    })
}

async fn fetch_diff_symbols(
    pool: &PgPool,
    source_id: i32,
    package_filter: Option<&str>,
) -> Result<Vec<DiffSymRow>> {
    let prefix = package_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|p| format!("{p}%"));

    let rows = sqlx::query_as::<_, DiffSymRow>(
        r#"
        SELECT fqcn, member_name, kind, jvm_descriptor, access_flags
        FROM symbols
        WHERE source_id = $1
          AND ($2::text IS NULL OR fqcn LIKE $2)
        "#,
    )
    .bind(source_id)
    .bind(prefix)
    .fetch_all(pool)
    .await?;

    Ok(rows)
}

async fn compute_profile_impacts(
    pool: &PgPool,
    profile_id: i32,
    removed_types: &[String],
    removed_members: &[DiffMemberChange],
    changed_descriptors: &[DiffMemberChange],
    changed_visibility: &[DiffMemberChange],
) -> Result<Vec<DiffImpactItem>> {
    let removed_type_set: HashSet<&str> = removed_types.iter().map(String::as_str).collect();
    let mut impacts = Vec::new();

    // 1. Cross-reference hooks in workspace/mod sources of the active Profile
    let hooks = sqlx::query_as::<_, ImpactHookRow>(
        r#"
        SELECT h.hook_kind, h.file_path, h.line, h.target_fqcn, h.target_member, h.target_descriptor
        FROM hooks h
        JOIN profile_sources ps ON ps.source_id = h.source_id
        JOIN sources s ON s.id = h.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.tier != 'vanilla'
        "#,
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;

    for h in &hooks {
        if removed_type_set.contains(h.target_fqcn.as_str()) {
            impacts.push(DiffImpactItem {
                severity: "error".into(),
                reason: format!("{} targets removed type '{}'", h.hook_kind, h.target_fqcn),
                symbol: h.target_fqcn.clone(),
                file_path: h.file_path.clone(),
                line: Some(h.line),
                kind: h.hook_kind.clone(),
            });
            continue;
        }
        if let Some(tm) = &h.target_member {
            for rm in removed_members {
                if rm.fqcn == h.target_fqcn
                    && rm.member_name == *tm
                    && (h.target_descriptor.is_none() || h.target_descriptor == rm.old_descriptor)
                {
                    impacts.push(DiffImpactItem {
                        severity: "error".into(),
                        reason: format!(
                            "{} targets removed member '{}.{}'",
                            h.hook_kind, h.target_fqcn, tm
                        ),
                        symbol: format!("{}.{}", h.target_fqcn, tm),
                        file_path: h.file_path.clone(),
                        line: Some(h.line),
                        kind: h.hook_kind.clone(),
                    });
                }
            }
            for cd in changed_descriptors {
                if cd.fqcn == h.target_fqcn
                    && cd.member_name == *tm
                    && (h.target_descriptor.is_none() || h.target_descriptor == cd.old_descriptor)
                {
                    impacts.push(DiffImpactItem {
                        severity: "error".into(),
                        reason: format!(
                            "{} targets member '{}.{}' whose descriptor changed ({:?} -> {:?})",
                            h.hook_kind, h.target_fqcn, tm, cd.old_descriptor, cd.new_descriptor
                        ),
                        symbol: format!("{}.{}", h.target_fqcn, tm),
                        file_path: h.file_path.clone(),
                        line: Some(h.line),
                        kind: h.hook_kind.clone(),
                    });
                }
            }
            for cv in changed_visibility {
                if cv.fqcn == h.target_fqcn && cv.member_name == *tm {
                    impacts.push(DiffImpactItem {
                        severity: "warning".into(),
                        reason: format!(
                            "{} targets member '{}.{}' whose visibility changed ({:?} -> {:?})",
                            h.hook_kind, h.target_fqcn, tm, cv.old_visibility, cv.new_visibility
                        ),
                        symbol: format!("{}.{}", h.target_fqcn, tm),
                        file_path: h.file_path.clone(),
                        line: Some(h.line),
                        kind: h.hook_kind.clone(),
                    });
                }
            }
        }
    }

    // 2. Cross-reference type/import references in workspace_files
    let mut breaking_fqcns: HashSet<&str> = removed_type_set.clone();
    for m in removed_members.iter().chain(changed_descriptors.iter()) {
        breaking_fqcns.insert(m.fqcn.as_str());
    }

    if !breaking_fqcns.is_empty() {
        let ws_files: Vec<(String, String)> = sqlx::query_as(
            r#"
            SELECT wf.relative_path, wf.content
            FROM workspace_files wf
            JOIN profile_sources ps ON ps.source_id = wf.source_id
            JOIN sources s ON s.id = wf.source_id
            WHERE ps.profile_id = $1 AND s.enabled = TRUE AND s.tier = 'workspace'
            "#,
        )
        .bind(profile_id)
        .fetch_all(pool)
        .await?;

        for (rel_path, content) in &ws_files {
            for &fqcn in &breaking_fqcns {
                if content.contains(fqcn) {
                    let is_removed = removed_type_set.contains(fqcn);
                    let line_no = content
                        .lines()
                        .position(|l| l.contains(fqcn))
                        .map(|i| (i + 1) as i32);
                    impacts.push(DiffImpactItem {
                        severity: if is_removed { "error" } else { "warning" }.into(),
                        reason: if is_removed {
                            format!("Workspace file imports/references removed type '{fqcn}'")
                        } else {
                            format!("Workspace file references type '{fqcn}' which has breaking member changes")
                        },
                        symbol: fqcn.to_string(),
                        file_path: rel_path.clone(),
                        line: line_no,
                        kind: "workspace_reference".into(),
                    });
                }
            }
        }
    }

    Ok(impacts)
}
