pub mod diff;
pub mod knot;
pub mod validate;

use crate::db::{search, sources};
use crate::workers;
use anyhow::{Result, bail};
use mc_mcp_core::{
    bytecode::inspect_class_bytes,
    model::{BytecodeClassInfo, BytecodeMemberInfo, class_flags_to_modifiers, member_flags_to_modifiers},
};
use serde::Serialize;
use sqlx::PgPool;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
pub struct SourceCodeResponse {
    pub fqcn: String,
    pub source_tag: String,
    pub file_path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub total_lines: u32,
    pub content: String,
    pub numbered_content: String,
}

/// Resolve and read Java source code for a class (or specific member / line range)
/// respecting Profile tier priority (workspace 100 > maven 50 > vanilla 10).
pub async fn load_class_source_code(
    pool: &PgPool,
    profile_id: i32,
    fqcn: &str,
    member: Option<&str>,
    source_origin: Option<&str>,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> Result<SourceCodeResponse> {
    let syms = search::resolve_class_symbols(pool, profile_id, fqcn, source_origin).await?;
    let type_sym = syms
        .iter()
        .find(|s| s.member_name.is_none())
        .or_else(|| syms.first())
        .ok_or_else(|| anyhow::anyhow!("symbol '{fqcn}' not found in active profile"))?;

    let source_rec = sources::get_source_by_id(pool, type_sym.source_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("backing source {} not found", type_sym.source_id))?;

    let raw_source = if source_rec.tier == "workspace" {
        sources::get_workspace_file_content(pool, source_rec.id, &type_sym.file_path)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "workspace file '{}' not found in database",
                    type_sym.file_path
                )
            })?
    } else {
        let jar_path = source_rec.sources_jar_path.as_deref().ok_or_else(|| {
            anyhow::anyhow!(
                "source '{}' has no sources JAR available on disk",
                type_sym.source_tag
            )
        })?;
        let candidate_paths = build_java_entry_candidates(&type_sym.file_path, fqcn);
        let jar = Path::new(jar_path);
        let mut found = None;
        for cand in &candidate_paths {
            if let Some(txt) = workers::read_zip_entry_string(jar, cand)? {
                found = Some(txt);
                break;
            }
        }
        found.ok_or_else(|| {
            anyhow::anyhow!(
                "Java source entry '{}' not found in {}",
                type_sym.file_path,
                jar_path
            )
        })?
    };

    let all_lines: Vec<&str> = raw_source.lines().collect();
    let total_lines = all_lines.len().max(1) as u32;

    let (mut req_start, mut req_end) = (
        start_line.unwrap_or(1).max(1),
        end_line.unwrap_or(total_lines).min(total_lines),
    );

    if let Some(member_name) = member.map(str::trim).filter(|s| !s.is_empty()) {
        let m_sym = syms
            .iter()
            .find(|s| s.member_name.as_deref() == Some(member_name))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "member '{member_name}' not found on '{fqcn}' in {}",
                    type_sym.source_tag
                )
            })?;
        if let Some(ls) = m_sym.line_start {
            let mut slice_start = (ls as u32).max(1);
            // Include immediately preceding Javadoc block if present
            if slice_start > 1 {
                let mut probe = (slice_start - 1) as usize;
                while probe > 0 {
                    let prev = all_lines[probe - 1].trim();
                    if prev.ends_with("*/") || prev.starts_with('*') || prev.starts_with("/**") || prev.starts_with('@') {
                        slice_start = probe as u32;
                        if prev.starts_with("/**") {
                            break;
                        }
                        probe -= 1;
                    } else {
                        break;
                    }
                }
            }
            let slice_end = m_sym
                .line_end
                .map(|e| (e as u32).min(total_lines))
                .unwrap_or((slice_start + 30).min(total_lines));
            req_start = slice_start;
            req_end = slice_end.max(req_start);
        }
    }

    if req_start > req_end {
        req_end = req_start;
    }

    let start_idx = (req_start.saturating_sub(1) as usize).min(all_lines.len());
    let end_idx = (req_end as usize).min(all_lines.len());
    let slice = &all_lines[start_idx..end_idx];
    let content = slice.join("\n");
    let numbered_content = slice
        .iter()
        .enumerate()
        .map(|(i, line)| format!("{:>5} | {line}", req_start as usize + i))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(SourceCodeResponse {
        fqcn: type_sym.fqcn.clone(),
        source_tag: type_sym.source_tag.clone(),
        file_path: type_sym.file_path.clone(),
        start_line: req_start,
        end_line: req_end,
        total_lines,
        content,
        numbered_content,
    })
}

/// Inspect exact Java 25 bytecode for a class from its binary `.jar` on disk (with fallback
/// to DB symbol descriptors if no binary JAR exists, e.g., workspace-only Java sources).
/// When `include_inherited` is true, appends inherited fields & methods from superclasses and interfaces.
pub async fn load_class_bytecode(
    pool: &PgPool,
    profile_id: i32,
    fqcn: &str,
    source_origin: Option<&str>,
    include_inherited: bool,
) -> Result<BytecodeClassInfo> {
    let mut info = load_single_class_bytecode(pool, profile_id, fqcn, source_origin).await?;

    if include_inherited {
        let ancestors = search::collect_ancestor_fqcns(pool, profile_id, fqcn, 12).await?;
        for anc in ancestors {
            if let Ok(anc_info) = load_single_class_bytecode(pool, profile_id, &anc, None).await {
                for f in anc_info.fields {
                    // Exclude private fields on superclasses from inherited list unless desired; keep non-private
                    if (f.access_flags & 0x0002) == 0 {
                        info.fields.push(f);
                    }
                }
                for m in anc_info.methods {
                    if m.name != "<init>" && m.name != "<clinit>" && (m.access_flags & 0x0002) == 0
                    {
                        let already_present = info
                            .methods
                            .iter()
                            .any(|existing| existing.name == m.name && existing.descriptor == m.descriptor);
                        if !already_present {
                            info.methods.push(m);
                        }
                    }
                }
            }
        }
    }

    Ok(info)
}

async fn load_single_class_bytecode(
    pool: &PgPool,
    profile_id: i32,
    fqcn: &str,
    source_origin: Option<&str>,
) -> Result<BytecodeClassInfo> {
    let syms = search::resolve_class_symbols(pool, profile_id, fqcn, source_origin).await?;
    let type_sym = syms
        .iter()
        .find(|s| s.member_name.is_none())
        .or_else(|| syms.first())
        .ok_or_else(|| anyhow::anyhow!("class '{fqcn}' not found in active profile"))?;

    let source_rec = sources::get_source_by_id(pool, type_sym.source_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("backing source {} not found", type_sym.source_id))?;

    // Prefer reading raw .class bytes directly from binary_jar_path for full Java 25 metadata
    // (including Record components & exact major/minor class version).
    if let Some(bin_path) = &source_rec.binary_jar_path {
        let entry_name = format!("{}.class", fqcn.replace('.', "/"));
        let bin = Path::new(bin_path);
        // Fast path: if file_path records a nested binary jar prefix (e.g. `META-INF/jars/foo.jar!/...`),
        // try that nested jar directly first before scanning all nested jars.
        if let Some((jar_prefix, _)) = type_sym.file_path.rsplit_once("!/")
            && !jar_prefix.ends_with("-sources.jar")
        {
            let prefixed = format!("{jar_prefix}!/{entry_name}");
            if let Ok(Some(bytes)) = workers::read_zip_entry_bytes(bin, &prefixed) {
                return inspect_class_bytes(&bytes);
            }
        }
        if let Ok(Some(bytes)) = workers::read_zip_entry_bytes(bin, &entry_name) {
            return inspect_class_bytes(&bytes);
        }
    }

    // Fallback: synthesize BytecodeClassInfo from indexed DB symbols
    let flags = type_sym.access_flags.unwrap_or(0);
    let interfaces: Vec<String> = serde_json::from_value(type_sym.interfaces.clone())
        .unwrap_or_default();
    let mut fields = Vec::new();
    let mut methods = Vec::new();
    for s in &syms {
        let Some(mname) = &s.member_name else {
            continue;
        };
        let mflags = s.access_flags.unwrap_or(0);
        let desc = s.jvm_descriptor.clone().unwrap_or_default();
        if s.kind == "field" {
            fields.push(BytecodeMemberInfo {
                name: mname.clone(),
                kind: "field".into(),
                descriptor: desc,
                access_flags: mflags,
                modifiers: member_flags_to_modifiers(mflags, false),
                signature: s.signature.clone(),
                declared_in: fqcn.to_string(),
            });
        } else {
            methods.push(BytecodeMemberInfo {
                name: mname.clone(),
                kind: s.kind.clone(),
                descriptor: desc,
                access_flags: mflags,
                modifiers: member_flags_to_modifiers(mflags, true),
                signature: s.signature.clone(),
                declared_in: fqcn.to_string(),
            });
        }
    }

    if syms.is_empty() {
        bail!("class '{fqcn}' not found");
    }

    Ok(BytecodeClassInfo {
        fqcn: type_sym.fqcn.clone(),
        internal_name: type_sym.fqcn.replace('.', "/"),
        simple_name: type_sym.simple_name.clone(),
        kind: type_sym.kind.clone(),
        major_version: 69,
        minor_version: 0,
        java_version_label: "Java 25 (AST fallback)".to_string(),
        access_flags: flags,
        modifiers: class_flags_to_modifiers(flags),
        super_fqcn: type_sym.super_fqcn.clone(),
        interfaces,
        record_components: Vec::new(),
        fields,
        methods,
    })
}

fn build_java_entry_candidates(file_path: &str, fqcn: &str) -> Vec<String> {
    let mut cands = Vec::new();
    let cleaned = file_path.trim_start_matches('/');
    if !cleaned.is_empty() {
        cands.push(cleaned.to_string());
    }
    let top = fqcn.split('$').next().unwrap_or(fqcn);
    let derived = format!("{}.java", top.replace('.', "/"));
    if !cands.contains(&derived) {
        cands.push(derived);
    }
    cands
}
