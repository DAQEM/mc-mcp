use crate::db::search;
use anyhow::Result;
use mc_mcp_core::model::{HookDiagnostic, ValidationReport};
use sqlx::{FromRow, PgPool};
use std::collections::HashMap;

#[derive(Debug, FromRow)]
struct HookRow {
    hook_kind: String,
    loader: String,
    file_path: String,
    line: i32,
    target_fqcn: String,
    target_member: Option<String>,
    target_descriptor: Option<String>,
    raw_spec: String,
    metadata: serde_json::Value,
}

#[derive(Debug, Clone)]
struct ResolvedClass {
    kind: String,
    access_flags: i32,
    members: Vec<ResolvedMember>,
}

#[derive(Debug, Clone)]
struct ResolvedMember {
    name: String,
    kind: String,
    descriptor: Option<String>,
    access_flags: i32,
    declared_in: String,
}

/// Validate all Mixin, Fabric Access Widener, and NeoForge Access Transformer hooks
/// in the active Profile against priority-resolved JVM bytecode symbols.
pub async fn validate_profile_hooks(
    pool: &PgPool,
    profile_id: i32,
    profile_slug: &str,
    loader_filter: Option<&str>,
    origin_filter: Option<&str>,
) -> Result<ValidationReport> {
    let hooks = sqlx::query_as::<_, HookRow>(
        r#"
        SELECT h.hook_kind, h.loader, h.file_path, h.line, h.target_fqcn,
               h.target_member, h.target_descriptor, h.raw_spec, h.metadata
        FROM hooks h
        JOIN profile_sources ps ON ps.source_id = h.source_id
        JOIN sources s ON s.id = h.source_id
        WHERE ps.profile_id = $1
          AND s.enabled = TRUE
          AND s.status = 'ready'
          AND h.hook_kind IN ('mixin', 'access_widener', 'access_transformer')
          AND ($2::text IS NULL OR h.loader = $2)
          AND ($3::text IS NULL OR s.origin = $3)
        ORDER BY h.file_path ASC, h.line ASC
        "#,
    )
    .bind(profile_id)
    .bind(loader_filter)
    .bind(origin_filter)
    .fetch_all(pool)
    .await?;

    let mut class_cache: HashMap<String, Option<ResolvedClass>> = HashMap::new();
    let mut diagnostics: Vec<HookDiagnostic> = Vec::new();
    let mut passed = 0usize;

    for hook in &hooks {
        let target_class =
            resolve_class_with_inheritance(pool, profile_id, &hook.target_fqcn, &mut class_cache)
                .await?;

        let diag = match hook.hook_kind.as_str() {
            "access_widener" => validate_access_widener_hook(hook, target_class.as_ref()),
            "access_transformer" => validate_access_transformer_hook(hook, target_class.as_ref()),
            "mixin" => validate_mixin_hook(hook, target_class.as_ref()),
            _ => None,
        };

        if let Some(d) = diag {
            diagnostics.push(d);
        } else {
            passed += 1;
        }
    }

    let errors = diagnostics.iter().filter(|d| d.severity == "error").count();
    let warnings = diagnostics
        .iter()
        .filter(|d| d.severity == "warning")
        .count();

    Ok(ValidationReport {
        profile_slug: profile_slug.to_string(),
        total_hooks: hooks.len(),
        passed,
        warnings,
        errors,
        diagnostics,
    })
}

async fn resolve_class_with_inheritance(
    pool: &PgPool,
    profile_id: i32,
    fqcn: &str,
    cache: &mut HashMap<String, Option<ResolvedClass>>,
) -> Result<Option<ResolvedClass>> {
    if let Some(existing) = cache.get(fqcn) {
        return Ok(existing.clone());
    }

    let syms = search::resolve_class_symbols(pool, profile_id, fqcn, None).await?;
    let Some(type_sym) = syms.iter().find(|s| s.member_name.is_none()) else {
        cache.insert(fqcn.to_string(), None);
        return Ok(None);
    };

    let mut members: Vec<ResolvedMember> = syms
        .iter()
        .filter_map(|s| {
            s.member_name.as_ref().map(|m| ResolvedMember {
                name: m.clone(),
                kind: s.kind.clone(),
                descriptor: s.jvm_descriptor.clone(),
                access_flags: s.access_flags.unwrap_or(0),
                declared_in: fqcn.to_string(),
            })
        })
        .collect();

    // Also include inherited members from superclasses & interfaces
    let ancestors = search::collect_ancestor_fqcns(pool, profile_id, fqcn, 10).await?;
    for anc in ancestors {
        let anc_syms = search::resolve_class_symbols(pool, profile_id, &anc, None).await?;
        for s in anc_syms {
            if let Some(m) = s.member_name {
                members.push(ResolvedMember {
                    name: m,
                    kind: s.kind,
                    descriptor: s.jvm_descriptor,
                    access_flags: s.access_flags.unwrap_or(0),
                    declared_in: anc.clone(),
                });
            }
        }
    }

    let resolved = ResolvedClass {
        kind: type_sym.kind.clone(),
        access_flags: type_sym.access_flags.unwrap_or(0),
        members,
    };
    cache.insert(fqcn.to_string(), Some(resolved.clone()));
    Ok(Some(resolved))
}

fn validate_access_widener_hook(
    hook: &HookRow,
    target_class: Option<&ResolvedClass>,
) -> Option<HookDiagnostic> {
    if hook
        .metadata
        .get("malformed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return Some(make_diag(
            "error",
            hook,
            format!("Malformed access widener line: '{}'", hook.raw_spec),
            vec![],
        ));
    }

    let access = hook
        .metadata
        .get("access")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !matches!(access, "accessible" | "extendable" | "mutable") {
        return Some(make_diag(
            "error",
            hook,
            format!("Invalid access widener modifier '{access}' (expected accessible|extendable|mutable)"),
            vec![],
        ));
    }

    let target_kind = hook
        .metadata
        .get("target_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("class");

    let Some(cls) = target_class else {
        return Some(make_diag(
            "error",
            hook,
            format!("Target class '{}' not found in active profile", hook.target_fqcn),
            vec![],
        ));
    };

    match target_kind {
        "class" => {
            if access == "mutable" {
                return Some(make_diag(
                    "error",
                    hook,
                    "Access widener 'mutable' is only valid on fields, not classes".into(),
                    vec![],
                ));
            }
            if access == "extendable" && cls.kind == "enum" {
                return Some(make_diag(
                    "warning",
                    hook,
                    format!("Target '{}' is an enum and cannot normally be extended", hook.target_fqcn),
                    vec![],
                ));
            }
            if access == "accessible" && (cls.access_flags & 0x0001) != 0 {
                return Some(make_diag(
                    "warning",
                    hook,
                    format!("Redundant rule: class '{}' is already public", hook.target_fqcn),
                    vec![],
                ));
            }
            None
        }
        "field" => {
            if access == "extendable" {
                return Some(make_diag(
                    "error",
                    hook,
                    "Access widener 'extendable' is not valid on fields (use 'accessible' or 'mutable')".into(),
                    vec![],
                ));
            }
            let Some(field_name) = hook.target_member.as_deref() else {
                return Some(make_diag("error", hook, "Missing field name".into(), vec![]));
            };
            let req_desc = hook.target_descriptor.as_deref().unwrap_or("");
            let field_matches: Vec<&ResolvedMember> = cls
                .members
                .iter()
                .filter(|m| m.kind == "field" && m.name == field_name)
                .collect();

            if field_matches.is_empty() {
                let suggestions = suggest_members(&cls.members, "field", field_name);
                return Some(make_diag(
                    "error",
                    hook,
                    format!("Field '{}' not found on '{}'", field_name, hook.target_fqcn),
                    suggestions,
                ));
            }

            if let Some(exact) = field_matches
                .iter()
                .find(|m| m.descriptor.as_deref() == Some(req_desc))
            {
                if access == "mutable" && (exact.access_flags & 0x0010) == 0 {
                    return Some(make_diag(
                        "warning",
                        hook,
                        format!("Redundant 'mutable': field '{field_name}' is not final"),
                        vec![],
                    ));
                }
                None
            } else {
                let suggestions: Vec<String> = field_matches
                    .iter()
                    .filter_map(|m| m.descriptor.as_ref().map(|d| format!("{} {d}", m.name)))
                    .collect();
                Some(make_diag(
                    "error",
                    hook,
                    format!(
                        "Field descriptor mismatch for '{}.{}': expected '{}', found {:?}",
                        hook.target_fqcn, field_name, req_desc, suggestions
                    ),
                    suggestions,
                ))
            }
        }
        "method" => {
            if access == "mutable" {
                return Some(make_diag(
                    "error",
                    hook,
                    "Access widener 'mutable' is not valid on methods".into(),
                    vec![],
                ));
            }
            let Some(method_name) = hook.target_member.as_deref() else {
                return Some(make_diag("error", hook, "Missing method name".into(), vec![]));
            };
            let req_desc = hook.target_descriptor.as_deref().unwrap_or("");
            let method_matches: Vec<&ResolvedMember> = cls
                .members
                .iter()
                .filter(|m| {
                    (m.kind == "method" || m.kind == "constructor") && m.name == method_name
                })
                .collect();

            if method_matches.is_empty() {
                let suggestions = suggest_members(&cls.members, "method", method_name);
                return Some(make_diag(
                    "error",
                    hook,
                    format!("Method '{}' not found on '{}'", method_name, hook.target_fqcn),
                    suggestions,
                ));
            }

            if method_matches
                .iter()
                .any(|m| m.descriptor.as_deref() == Some(req_desc))
            {
                None
            } else {
                let suggestions: Vec<String> = method_matches
                    .iter()
                    .filter_map(|m| m.descriptor.as_ref().map(|d| format!("{}{d}", m.name)))
                    .collect();
                Some(make_diag(
                    "error",
                    hook,
                    format!(
                        "Method descriptor mismatch for '{}.{}': specified '{}'",
                        hook.target_fqcn, method_name, req_desc
                    ),
                    suggestions,
                ))
            }
        }
        other => Some(make_diag(
            "error",
            hook,
            format!("Unknown access widener target kind '{other}'"),
            vec![],
        )),
    }
}

fn validate_access_transformer_hook(
    hook: &HookRow,
    target_class: Option<&ResolvedClass>,
) -> Option<HookDiagnostic> {
    let modifier = hook
        .metadata
        .get("modifier")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let (base_vis, final_mod) = if let Some(v) = modifier.strip_suffix("-f") {
        (v, Some("-f"))
    } else if let Some(v) = modifier.strip_suffix("+f") {
        (v, Some("+f"))
    } else {
        (modifier, None)
    };

    if !matches!(base_vis, "public" | "protected" | "default" | "private") {
        return Some(make_diag(
            "error",
            hook,
            format!(
                "Invalid NeoForge Access Transformer modifier '{modifier}' (expected public|protected|default|private with optional -f/+f)"
            ),
            vec![],
        ));
    }

    let Some(cls) = target_class else {
        return Some(make_diag(
            "error",
            hook,
            format!("Target class '{}' not found in active profile", hook.target_fqcn),
            vec![],
        ));
    };

    let target_kind = hook
        .metadata
        .get("target_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("class");

    match target_kind {
        "class" => {
            if final_mod == Some("+f")
                && ((cls.access_flags & 0x0400) != 0 || cls.kind == "interface")
            {
                return Some(make_diag(
                    "error",
                    hook,
                    format!(
                        "Illegal '+f' modifier on abstract class or interface '{}'",
                        hook.target_fqcn
                    ),
                    vec![],
                ));
            }
            None
        }
        "wildcard_fields" | "wildcard_methods" => None,
        "field" => {
            let Some(fname) = hook.target_member.as_deref() else {
                return Some(make_diag("error", hook, "Missing field name".into(), vec![]));
            };
            let found = cls
                .members
                .iter()
                .any(|m| m.kind == "field" && m.name == fname);
            if !found {
                let suggestions = suggest_members(&cls.members, "field", fname);
                return Some(make_diag(
                    "error",
                    hook,
                    format!("Field '{}' not found on '{}'", fname, hook.target_fqcn),
                    suggestions,
                ));
            }
            None
        }
        "method" => {
            let Some(mname) = hook.target_member.as_deref() else {
                return Some(make_diag("error", hook, "Missing method name".into(), vec![]));
            };
            let req_desc = hook.target_descriptor.as_deref().unwrap_or("");
            let matches: Vec<&ResolvedMember> = cls
                .members
                .iter()
                .filter(|m| (m.kind == "method" || m.kind == "constructor") && m.name == mname)
                .collect();
            if matches.is_empty() {
                let suggestions = suggest_members(&cls.members, "method", mname);
                return Some(make_diag(
                    "error",
                    hook,
                    format!("Method '{}' not found on '{}'", mname, hook.target_fqcn),
                    suggestions,
                ));
            }
            if let Some(exact) = matches
                .iter()
                .find(|m| m.descriptor.as_deref() == Some(req_desc))
            {
                if final_mod == Some("+f")
                    && ((exact.access_flags & 0x0400) != 0 || cls.kind == "interface")
                {
                    return Some(make_diag(
                        "error",
                        hook,
                        format!(
                            "Illegal '+f' modifier on abstract/interface method '{}.{}{}'",
                            hook.target_fqcn, mname, req_desc
                        ),
                        vec![],
                    ));
                }
                None
            } else {
                let suggestions: Vec<String> = matches
                    .iter()
                    .filter_map(|m| m.descriptor.as_ref().map(|d| format!("{}{d}", m.name)))
                    .collect();
                Some(make_diag(
                    "error",
                    hook,
                    format!(
                        "Method descriptor mismatch for '{}.{}': specified '{}'",
                        hook.target_fqcn, mname, req_desc
                    ),
                    suggestions,
                ))
            }
        }
        _ => None,
    }
}

fn validate_mixin_hook(
    hook: &HookRow,
    target_class: Option<&ResolvedClass>,
) -> Option<HookDiagnostic> {
    let ann = hook
        .metadata
        .get("annotation")
        .and_then(|v| v.as_str())
        .unwrap_or("Mixin");

    let Some(cls) = target_class else {
        return Some(make_diag(
            "error",
            hook,
            format!(
                "@{} target class '{}' not found in active profile",
                ann, hook.target_fqcn
            ),
            vec![],
        ));
    };

    if ann == "Mixin" || hook.target_member.is_none() {
        return None;
    }

    let member_name = hook.target_member.as_deref().unwrap_or("");
    let member_kind = hook
        .metadata
        .get("member_kind")
        .and_then(|v| v.as_str())
        .unwrap_or("method");

    if member_kind == "field" {
        let found = cls
            .members
            .iter()
            .any(|m| m.kind == "field" && m.name == member_name);
        if !found {
            let suggestions = suggest_members(&cls.members, "field", member_name);
            return Some(make_diag(
                "error",
                hook,
                format!(
                    "@{} target field '{}' not found on '{}'",
                    ann, member_name, hook.target_fqcn
                ),
                suggestions,
            ));
        }
        return None;
    }

    // Method/constructor target check
    let matches: Vec<&ResolvedMember> = cls
        .members
        .iter()
        .filter(|m| (m.kind == "method" || m.kind == "constructor") && m.name == member_name)
        .collect();

    if matches.is_empty() {
        let suggestions = suggest_members(&cls.members, "method", member_name);
        return Some(make_diag(
            "error",
            hook,
            format!(
                "@{} target method '{}' not found on '{}'",
                ann, member_name, hook.target_fqcn
            ),
            suggestions,
        ));
    }

    if let Some(req_desc) = hook.target_descriptor.as_deref() {
        let exact = matches
            .iter()
            .any(|m| m.descriptor.as_deref() == Some(req_desc));
        if !exact {
            let suggestions: Vec<String> = matches
                .iter()
                .filter_map(|m| m.descriptor.as_ref().map(|d| format!("{}{d}", m.name)))
                .collect();
            return Some(make_diag(
                "error",
                hook,
                format!(
                    "@{} descriptor mismatch for '{}.{}': selector specified '{}'",
                    ann, hook.target_fqcn, member_name, req_desc
                ),
                suggestions,
            ));
        }
    } else if matches.len() > 1 && ann != "Shadow" {
        let suggestions: Vec<String> = matches
            .iter()
            .filter_map(|m| m.descriptor.as_ref().map(|d| format!("{}{d}", m.name)))
            .collect();
        return Some(make_diag(
            "warning",
            hook,
            format!(
                "@{} target '{}.{}' is overloaded ({} overloads); specify full JVM descriptor for determinism",
                ann,
                hook.target_fqcn,
                member_name,
                matches.len()
            ),
            suggestions,
        ));
    }

    None
}

fn suggest_members(members: &[ResolvedMember], kind: &str, needle: &str) -> Vec<String> {
    let needle_lower = needle.to_ascii_lowercase();
    let mut scored: Vec<(usize, String)> = members
        .iter()
        .filter(|m| {
            if kind == "field" {
                m.kind == "field"
            } else {
                m.kind == "method" || m.kind == "constructor"
            }
        })
        .filter_map(|m| {
            let m_lower = m.name.to_ascii_lowercase();
            let dist = if m_lower.contains(&needle_lower) || needle_lower.contains(&m_lower) {
                1
            } else {
                let d = levenshtein(&needle_lower, &m_lower);
                if d <= 4 { d + 1 } else { return None; }
            };
            let label = match &m.descriptor {
                Some(desc) if kind == "field" => format!("{} {desc} ({})", m.name, m.declared_in),
                Some(desc) => format!("{}{desc} ({})", m.name, m.declared_in),
                None => format!("{} ({})", m.name, m.declared_in),
            };
            Some((dist, label))
        })
        .collect();
    scored.sort_by_key(|(d, _)| *d);
    scored.dedup_by(|a, b| a.1 == b.1);
    scored.into_iter().take(5).map(|(_, s)| s).collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0; b_chars.len() + 1];
    for (i, ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn make_diag(
    severity: &str,
    hook: &HookRow,
    message: String,
    suggested_matches: Vec<String>,
) -> HookDiagnostic {
    HookDiagnostic {
        severity: severity.to_string(),
        hook_kind: hook.hook_kind.clone(),
        loader: hook.loader.clone(),
        file_path: hook.file_path.clone(),
        line: hook.line,
        target_fqcn: hook.target_fqcn.clone(),
        message,
        suggested_matches,
    }
}
