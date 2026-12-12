use crate::java_ast::parse_java_source;
use crate::model::{ExtractedHook, internal_to_fqcn};
use anyhow::Result;
use regex::Regex;
use serde_json::json;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Parse a Fabric Access Widener file (`accessWidener v2 named` or `v1 named`).
pub fn parse_access_widener(file_path: &str, content: &str, loader: &str) -> Vec<ExtractedHook> {
    let mut hooks = Vec::new();
    let mut header_version = "v2".to_string();
    let mut header_namespace = "named".to_string();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = (idx + 1) as i32;
        let line = strip_hash_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first().copied() == Some("accessWidener") {
            if let Some(v) = tokens.get(1) {
                header_version = (*v).to_string();
            }
            if let Some(ns) = tokens.get(2) {
                header_namespace = (*ns).to_string();
            }
            continue;
        }
        if tokens.len() < 3 {
            continue;
        }
        let access_raw = tokens[0];
        let access = access_raw.trim_start_matches("transitive-");
        let transitive = access_raw.starts_with("transitive-");
        let target_kind = tokens[1];
        let target_fqcn = internal_to_fqcn(tokens[2]);

        match target_kind {
            "class" => {
                hooks.push(ExtractedHook {
                    hook_kind: "access_widener".to_string(),
                    loader: loader.to_string(),
                    file_path: file_path.to_string(),
                    line: line_no,
                    target_fqcn,
                    target_member: None,
                    target_descriptor: None,
                    raw_spec: line.to_string(),
                    metadata: json!({
                        "access": access,
                        "transitive": transitive,
                        "target_kind": "class",
                        "version": header_version,
                        "namespace": header_namespace,
                    }),
                });
            }
            "method" | "field" if tokens.len() >= 5 => {
                hooks.push(ExtractedHook {
                    hook_kind: "access_widener".to_string(),
                    loader: loader.to_string(),
                    file_path: file_path.to_string(),
                    line: line_no,
                    target_fqcn,
                    target_member: Some(tokens[3].to_string()),
                    target_descriptor: Some(tokens[4].to_string()),
                    raw_spec: line.to_string(),
                    metadata: json!({
                        "access": access,
                        "transitive": transitive,
                        "target_kind": target_kind,
                        "version": header_version,
                        "namespace": header_namespace,
                    }),
                });
            }
            _ => {
                hooks.push(ExtractedHook {
                    hook_kind: "access_widener".to_string(),
                    loader: loader.to_string(),
                    file_path: file_path.to_string(),
                    line: line_no,
                    target_fqcn,
                    target_member: tokens.get(3).map(|s| (*s).to_string()),
                    target_descriptor: tokens.get(4).map(|s| (*s).to_string()),
                    raw_spec: line.to_string(),
                    metadata: json!({
                        "access": access,
                        "transitive": transitive,
                        "target_kind": target_kind,
                        "malformed": true,
                    }),
                });
            }
        }
    }

    hooks
}

/// Parse a NeoForge Access Transformer (`META-INF/accesstransformer.cfg`).
pub fn parse_access_transformer(file_path: &str, content: &str, loader: &str) -> Vec<ExtractedHook> {
    let mut hooks = Vec::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = (idx + 1) as i32;
        let line = strip_hash_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        let modifier = tokens[0];
        let target_fqcn = internal_to_fqcn(tokens[1]);

        let (target_kind, target_member, target_descriptor) = match tokens.get(2).copied() {
            None => ("class", None, None),
            Some("*") => ("wildcard_fields", Some("*".to_string()), None),
            Some("*()") => ("wildcard_methods", Some("*()".to_string()), None),
            Some(member_spec) => {
                if let Some(paren_idx) = member_spec.find('(') {
                    let name = &member_spec[..paren_idx];
                    let desc = &member_spec[paren_idx..];
                    (
                        "method",
                        Some(name.to_string()),
                        Some(desc.to_string()),
                    )
                } else {
                    ("field", Some(member_spec.to_string()), None)
                }
            }
        };

        hooks.push(ExtractedHook {
            hook_kind: "access_transformer".to_string(),
            loader: loader.to_string(),
            file_path: file_path.to_string(),
            line: line_no,
            target_fqcn,
            target_member,
            target_descriptor,
            raw_spec: line.to_string(),
            metadata: json!({
                "modifier": modifier,
                "target_kind": target_kind,
            }),
        });
    }
    hooks
}

/// Parse a `META-INF/services/<service_fqcn>` file into `service_loader` hooks.
pub fn parse_service_loader_file(
    file_path: &str,
    content: &str,
    loader: &str,
) -> Vec<ExtractedHook> {
    let service_fqcn = file_path
        .rsplit("META-INF/services/")
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if service_fqcn.is_empty() || service_fqcn.contains('/') {
        return Vec::new();
    }

    let mut hooks = Vec::new();
    for (idx, raw_line) in content.lines().enumerate() {
        let line = strip_hash_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        hooks.push(ExtractedHook {
            hook_kind: "service_loader".to_string(),
            loader: loader.to_string(),
            file_path: file_path.to_string(),
            line: (idx + 1) as i32,
            target_fqcn: service_fqcn.clone(),
            target_member: Some(line.to_string()),
            target_descriptor: None,
            raw_spec: format!("{service_fqcn} -> {line}"),
            metadata: json!({
                "service": service_fqcn,
                "implementation": line,
            }),
        });
    }
    hooks
}

/// Parse a Mixin JSON configuration (`*.mixins.json`) for metadata / Knot checks.
pub fn parse_mixin_config_json(
    file_path: &str,
    content: &str,
    loader: &str,
) -> Vec<ExtractedHook> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(content) else {
        return Vec::new();
    };
    let pkg = val
        .get("package")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim_end_matches('.');
    let mut hooks = Vec::new();
    for section in ["mixins", "client", "server"] {
        if let Some(arr) = val.get(section).and_then(|v| v.as_array()) {
            for item in arr {
                if let Some(rel) = item.as_str() {
                    let mixin_fqcn = if pkg.is_empty() {
                        rel.to_string()
                    } else {
                        format!("{pkg}.{rel}")
                    };
                    hooks.push(ExtractedHook {
                        hook_kind: "loader_entrypoint".to_string(),
                        loader: loader.to_string(),
                        file_path: file_path.to_string(),
                        line: 1,
                        target_fqcn: mixin_fqcn,
                        target_member: Some(section.to_string()),
                        target_descriptor: None,
                        raw_spec: format!("mixin_config:{section}:{rel}"),
                        metadata: json!({
                            "kind": "mixin_config_entry",
                            "section": section,
                            "package": pkg,
                        }),
                    });
                }
            }
        }
    }
    hooks
}

/// Extract Mixin hooks (`@Mixin`, `@Shadow`, `@Accessor`, `@Invoker`, `@Inject`,
/// `@Redirect`, `@ModifyVariable`, `@ModifyArg`, `@ModifyArgs`, `@ModifyConstant`,
/// `@ModifyExpressionValue`, `@WrapOperation`, `@WrapMethod`, `@WrapWithCondition`)
/// from a Java source file.
pub fn extract_mixin_hooks_from_java(
    file_path: &str,
    source: &str,
    loader: &str,
) -> Result<Vec<ExtractedHook>> {
    let parsed = parse_java_source(file_path, source)?;
    let mut hooks = Vec::new();

    // Map each mixin class FQCN to its target class(es)
    let mut mixin_targets_by_class: HashMap<String, Vec<String>> = HashMap::new();

    for sym in &parsed.symbols {
        if sym.member_name.is_some() {
            continue;
        }
        for ann in &sym.annotations {
            if is_annotation(ann, "Mixin") {
                let targets = parse_mixin_annotation_targets(
                    ann,
                    parsed.package_name.as_deref(),
                    &parsed.imports,
                );
                if !targets.is_empty() {
                    for t in &targets {
                        hooks.push(ExtractedHook {
                            hook_kind: "mixin".to_string(),
                            loader: loader.to_string(),
                            file_path: file_path.to_string(),
                            line: sym.line_start.unwrap_or(1),
                            target_fqcn: t.clone(),
                            target_member: None,
                            target_descriptor: None,
                            raw_spec: ann.clone(),
                            metadata: json!({
                                "annotation": "Mixin",
                                "mixin_class": sym.fqcn,
                            }),
                        });
                    }
                    mixin_targets_by_class.insert(sym.fqcn.clone(), targets);
                }
            }
        }
    }

    if mixin_targets_by_class.is_empty() {
        return Ok(hooks);
    }

    for sym in &parsed.symbols {
        let Some(member_name) = &sym.member_name else {
            continue;
        };
        let Some(targets) = mixin_targets_by_class.get(&sym.fqcn) else {
            continue;
        };
        let line = sym.line_start.unwrap_or(1);

        for ann in &sym.annotations {
            if is_annotation(ann, "Shadow") {
                let is_field = sym.kind == "field";
                for target in targets {
                    hooks.push(ExtractedHook {
                        hook_kind: "mixin".to_string(),
                        loader: loader.to_string(),
                        file_path: file_path.to_string(),
                        line,
                        target_fqcn: target.clone(),
                        target_member: Some(member_name.clone()),
                        target_descriptor: None,
                        raw_spec: format!("{ann} {}", sym.signature),
                        metadata: json!({
                            "annotation": "Shadow",
                            "member_kind": if is_field { "field" } else { "method" },
                            "mixin_class": sym.fqcn,
                            "signature": sym.signature,
                        }),
                    });
                }
            } else if is_annotation(ann, "Accessor") {
                let explicit = extract_first_string_arg(ann);
                let inferred = explicit.unwrap_or_else(|| infer_accessor_field_name(member_name));
                for target in targets {
                    hooks.push(ExtractedHook {
                        hook_kind: "mixin".to_string(),
                        loader: loader.to_string(),
                        file_path: file_path.to_string(),
                        line,
                        target_fqcn: target.clone(),
                        target_member: Some(inferred.clone()),
                        target_descriptor: None,
                        raw_spec: format!("{ann} {}", sym.signature),
                        metadata: json!({
                            "annotation": "Accessor",
                            "member_kind": "field",
                            "mixin_class": sym.fqcn,
                            "mixin_method": member_name,
                        }),
                    });
                }
            } else if is_annotation(ann, "Invoker") {
                let explicit = extract_first_string_arg(ann);
                let inferred = explicit.unwrap_or_else(|| infer_invoker_method_name(member_name));
                let (m_name, m_desc) = split_mixin_selector(&inferred);
                for target in targets {
                    hooks.push(ExtractedHook {
                        hook_kind: "mixin".to_string(),
                        loader: loader.to_string(),
                        file_path: file_path.to_string(),
                        line,
                        target_fqcn: target.clone(),
                        target_member: Some(m_name.clone()),
                        target_descriptor: m_desc.clone(),
                        raw_spec: format!("{ann} {}", sym.signature),
                        metadata: json!({
                            "annotation": "Invoker",
                            "member_kind": "method",
                            "mixin_class": sym.fqcn,
                            "mixin_method": member_name,
                        }),
                    });
                }
            } else if let Some(inj_kind) = match_injector_annotation(ann) {
                let selectors = extract_named_string_list(ann, "method");
                for sel in selectors {
                    let (m_name, m_desc) = split_mixin_selector(&sel);
                    for target in targets {
                        hooks.push(ExtractedHook {
                            hook_kind: "mixin".to_string(),
                            loader: loader.to_string(),
                            file_path: file_path.to_string(),
                            line,
                            target_fqcn: target.clone(),
                            target_member: Some(m_name.clone()),
                            target_descriptor: m_desc.clone(),
                            raw_spec: ann.clone(),
                            metadata: json!({
                                "annotation": inj_kind,
                                "member_kind": "method",
                                "selector": sel,
                                "mixin_class": sym.fqcn,
                                "mixin_method": member_name,
                            }),
                        });
                    }
                }
            }
        }
    }

    Ok(hooks)
}

fn is_annotation(ann: &str, name: &str) -> bool {
    let trimmed = ann.trim().trim_start_matches('@');
    let head = trimmed.split('(').next().unwrap_or(trimmed).trim();
    let simple = head.rsplit('.').next().unwrap_or(head);
    simple == name
}

fn match_injector_annotation(ann: &str) -> Option<&'static str> {
    for name in [
        "Inject",
        "Redirect",
        "ModifyVariable",
        "ModifyArg",
        "ModifyArgs",
        "ModifyConstant",
        "ModifyExpressionValue",
        "WrapOperation",
        "WrapMethod",
        "WrapWithCondition",
    ] {
        if is_annotation(ann, name) {
            return Some(name);
        }
    }
    None
}

fn parse_mixin_annotation_targets(
    ann: &str,
    package_name: Option<&str>,
    imports: &HashMap<String, String>,
) -> Vec<String> {
    static CLASS_LIT_RE: OnceLock<Regex> = OnceLock::new();
    let class_re = CLASS_LIT_RE
        .get_or_init(|| Regex::new(r"([A-Za-z_][A-Za-z0-9_.$]*)\.class").expect("valid regex"));

    let mut targets = Vec::new();
    // 1. Class literals: Foo.class or net.minecraft.Foo.class
    for cap in class_re.captures_iter(ann) {
        if let Some(m) = cap.get(1) {
            let raw = m.as_str();
            let fqcn = if raw.contains('.') {
                // Could be Outer.Inner where Outer is imported
                let first = raw.split('.').next().unwrap_or(raw);
                if let Some(imp) = imports.get(first) {
                    let rest = &raw[first.len()..];
                    format!("{imp}{}", rest.replace('.', "$"))
                } else {
                    raw.to_string()
                }
            } else if let Some(imp) = imports.get(raw) {
                imp.clone()
            } else if let Some(pkg) = package_name {
                format!("{pkg}.{raw}")
            } else {
                raw.to_string()
            };
            if !targets.contains(&fqcn) {
                targets.push(fqcn);
            }
        }
    }

    // 2. String targets: targets = "net.minecraft..." or targets = {"a", "b"}
    for t in extract_named_string_list(ann, "targets") {
        let fqcn = internal_to_fqcn(&t);
        if !fqcn.is_empty() && !targets.contains(&fqcn) {
            targets.push(fqcn);
        }
    }

    targets
}

fn extract_first_string_arg(ann: &str) -> Option<String> {
    let start = ann.find('(')?;
    let inside = &ann[start + 1..];
    static STR_RE: OnceLock<Regex> = OnceLock::new();
    let re = STR_RE.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("valid regex"));
    re.captures(inside)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

fn extract_named_string_list(ann: &str, key: &str) -> Vec<String> {
    let Some(start) = ann.find('(') else {
        return Vec::new();
    };
    let inside = &ann[start + 1..];
    let pat = format!(r#"{key}\s*=\s*(\{{[^}}]*\}}|"[^"]*")"#);
    let Ok(re) = Regex::new(&pat) else {
        return Vec::new();
    };
    static STR_RE: OnceLock<Regex> = OnceLock::new();
    let str_re = STR_RE.get_or_init(|| Regex::new(r#""([^"]+)""#).expect("valid regex"));

    let mut out = Vec::new();
    if let Some(cap) = re.captures(inside)
        && let Some(val) = cap.get(1)
    {
        for s in str_re.captures_iter(val.as_str()) {
            if let Some(m) = s.get(1) {
                out.push(m.as_str().to_string());
            }
        }
    }
    out
}

/// Split a Mixin method selector like `tick(Lnet/minecraft/world/level/Level;)V` or `<init>(I)V` or `tick`
/// into `(method_name, Option<descriptor>)`.
pub fn split_mixin_selector(sel: &str) -> (String, Option<String>) {
    let trimmed = sel.trim();
    // Handle optional owner prefix `Lfoo/Bar;method(I)V`
    let after_owner = if trimmed.starts_with('L')
        && let Some(semi) = trimmed.find(';')
    {
        &trimmed[semi + 1..]
    } else {
        trimmed
    };
    if let Some(paren) = after_owner.find('(') {
        let name = after_owner[..paren].trim().to_string();
        let desc = after_owner[paren..].trim().to_string();
        (name, Some(desc))
    } else {
        (after_owner.to_string(), None)
    }
}

fn infer_accessor_field_name(method_name: &str) -> String {
    let stripped = method_name
        .strip_prefix("get")
        .or_else(|| method_name.strip_prefix("set"))
        .or_else(|| method_name.strip_prefix("is"))
        .unwrap_or(method_name);
    lowercase_first(stripped)
}

fn infer_invoker_method_name(method_name: &str) -> String {
    let stripped = method_name
        .strip_prefix("invoke")
        .or_else(|| method_name.strip_prefix("call"))
        .unwrap_or(method_name);
    lowercase_first(stripped)
}

fn lowercase_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => format!("{}{}", c.to_lowercase(), chars.as_str()),
        None => String::new(),
    }
}

fn strip_hash_comment(line: &str) -> &str {
    match line.find('#') {
        Some(idx) => &line[..idx],
        None => line,
    }
}
