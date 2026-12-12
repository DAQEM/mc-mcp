use crate::model::ExtractedSymbol;
use anyhow::{Context, Result};
use std::collections::HashMap;
use tree_sitter::{Node, Parser};

/// Parsed metadata for a Java source file, used by both symbol indexing and Mixin extraction.
#[derive(Debug, Clone)]
pub struct ParsedJavaFile {
    pub package_name: Option<String>,
    pub imports: HashMap<String, String>,
    pub wildcard_imports: Vec<String>,
    pub symbols: Vec<ExtractedSymbol>,
}

/// Extract all types, record components, fields, constructors, methods, annotations,
/// inheritance, line spans, and Javadoc comments from a Java 21–25 source file.
pub fn parse_java_source(file_path: &str, source: &str) -> Result<ParsedJavaFile> {
    let mut parser = Parser::new();
    let language = tree_sitter_java::LANGUAGE;
    parser
        .set_language(&language.into())
        .context("failed to load tree-sitter-java grammar")?;

    let tree = parser
        .parse(source, None)
        .context("tree-sitter failed to parse Java source")?;

    let root = tree.root_node();
    let bytes = source.as_bytes();

    let mut package_name: Option<String> = None;
    let mut imports: HashMap<String, String> = HashMap::new();
    let mut wildcard_imports: Vec<String> = Vec::new();

    let mut cursor = root.walk();
    for child in root.children(&mut cursor) {
        match child.kind() {
            "package_declaration" => {
                if let Some(name_node) = find_first_kind(child, &["scoped_identifier", "identifier"])
                {
                    package_name = Some(node_text(name_node, bytes).trim().to_string());
                }
            }
            "import_declaration" => {
                let text = node_text(child, bytes).trim().to_string();
                let is_static = text.contains("import static ");
                if !is_static {
                    let cleaned = text
                        .trim_start_matches("import")
                        .trim()
                        .trim_end_matches(';')
                        .trim();
                    if let Some(prefix) = cleaned.strip_suffix(".*") {
                        wildcard_imports.push(prefix.to_string());
                    } else if let Some(simple) = cleaned.rsplit('.').next() {
                        imports.insert(simple.to_string(), cleaned.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let mut symbols = Vec::new();
    let ctx = ExtractionContext {
        file_path,
        source,
        bytes,
        package_name: package_name.as_deref(),
        imports: &imports,
    };

    extract_declarations_in_node(&ctx, root, None, &mut symbols);

    Ok(ParsedJavaFile {
        package_name,
        imports,
        wildcard_imports,
        symbols,
    })
}

struct ExtractionContext<'a> {
    file_path: &'a str,
    source: &'a str,
    bytes: &'a [u8],
    package_name: Option<&'a str>,
    imports: &'a HashMap<String, String>,
}

impl<'a> ExtractionContext<'a> {
    fn resolve_type_name(&self, raw: &str) -> String {
        let stripped = strip_generics(raw);
        let base = stripped.trim();
        if base.is_empty() {
            return String::new();
        }
        if base.contains('.') {
            return base.to_string();
        }
        if let Some(full) = self.imports.get(base) {
            return full.clone();
        }
        // Standard java.lang types
        match base {
            "Object" | "String" | "Record" | "Enum" | "Throwable" | "Exception"
            | "RuntimeException" | "Number" | "Integer" | "Long" | "Double" | "Float"
            | "Boolean" | "Byte" | "Short" | "Character" | "Void" | "Class" | "Comparable"
            | "Iterable" | "Runnable" | "AutoCloseable" | "CharSequence" => {
                format!("java.lang.{base}")
            }
            _ => {
                if let Some(pkg) = self.package_name {
                    format!("{pkg}.{base}")
                } else {
                    base.to_string()
                }
            }
        }
    }

    fn make_fqcn(&self, enclosing_fqcn: Option<&str>, simple_name: &str) -> String {
        match enclosing_fqcn {
            Some(parent) => format!("{parent}${simple_name}"),
            None => match self.package_name {
                Some(pkg) if !pkg.is_empty() => format!("{pkg}.{simple_name}"),
                _ => simple_name.to_string(),
            },
        }
    }
}

fn extract_declarations_in_node(
    ctx: &ExtractionContext<'_>,
    parent: Node<'_>,
    enclosing_fqcn: Option<&str>,
    out: &mut Vec<ExtractedSymbol>,
) {
    let mut cursor = parent.walk();
    for child in parent.children(&mut cursor) {
        match child.kind() {
            "class_declaration" => {
                extract_type_decl(ctx, child, "class", enclosing_fqcn, out);
            }
            "interface_declaration" => {
                extract_type_decl(ctx, child, "interface", enclosing_fqcn, out);
            }
            "record_declaration" => {
                extract_type_decl(ctx, child, "record", enclosing_fqcn, out);
            }
            "enum_declaration" => {
                extract_type_decl(ctx, child, "enum", enclosing_fqcn, out);
            }
            "annotation_type_declaration" => {
                extract_type_decl(ctx, child, "annotation", enclosing_fqcn, out);
            }
            _ => {}
        }
    }
}

fn extract_type_decl(
    ctx: &ExtractionContext<'_>,
    node: Node<'_>,
    kind: &str,
    enclosing_fqcn: Option<&str>,
    out: &mut Vec<ExtractedSymbol>,
) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let simple_name = node_text(name_node, ctx.bytes).trim().to_string();
    let fqcn = ctx.make_fqcn(enclosing_fqcn, &simple_name);

    let (modifiers, annotations, access_flags) = extract_modifiers(node, ctx.bytes, true, kind);
    let javadoc = find_preceding_javadoc(node, ctx.source, ctx.bytes);

    let mut super_fqcn: Option<String> = None;
    let mut interfaces: Vec<String> = Vec::new();
    let mut permits: Vec<String> = Vec::new();

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        match child.kind() {
            "superclass" => {
                let raw = node_text(child, ctx.bytes)
                    .trim_start_matches("extends")
                    .trim();
                let resolved = ctx.resolve_type_name(raw);
                if !resolved.is_empty() {
                    super_fqcn = Some(resolved);
                }
            }
            "super_interfaces" | "extends_interfaces" => {
                extract_type_list_fqcns(ctx, child, &mut interfaces);
            }
            "permits" => {
                extract_type_list_fqcns(ctx, child, &mut permits);
            }
            _ => {}
        }
    }

    if kind == "record" && super_fqcn.is_none() {
        super_fqcn = Some("java.lang.Record".to_string());
    } else if kind == "enum" && super_fqcn.is_none() {
        super_fqcn = Some("java.lang.Enum".to_string());
    }

    // Build clean header signature (everything before the body `{`)
    let body_node = node.child_by_field_name("body");
    let header_end = body_node
        .map(|b| b.start_byte())
        .unwrap_or_else(|| node.end_byte());
    let header_raw = ctx.source.get(node.start_byte()..header_end).unwrap_or("");
    let signature = collapse_whitespace(strip_leading_annotations(header_raw, &modifiers, kind));

    let line_start = (node.start_position().row + 1) as i32;
    let line_end = (node.end_position().row + 1) as i32;

    out.push(ExtractedSymbol {
        file_path: ctx.file_path.to_string(),
        fqcn: fqcn.clone(),
        simple_name: simple_name.clone(),
        member_name: None,
        kind: kind.to_string(),
        signature,
        jvm_descriptor: None,
        access_flags: Some(access_flags),
        super_fqcn,
        interfaces,
        annotations,
        line_start: Some(line_start),
        line_end: Some(line_end),
        javadoc,
    });

    // If this is a record, also emit its record components as fields + accessor methods
    if kind == "record"
        && let Some(params_node) = node.child_by_field_name("parameters")
    {
        let mut pcur = params_node.walk();
        for pchild in params_node.children(&mut pcur) {
            if pchild.kind() == "formal_parameter"
                && let (Some(ty), Some(nm)) = (
                    pchild.child_by_field_name("type"),
                    pchild.child_by_field_name("name"),
                )
            {
                let ty_text = collapse_whitespace(node_text(ty, ctx.bytes));
                let nm_text = node_text(nm, ctx.bytes).trim().to_string();
                let ls = (pchild.start_position().row + 1) as i32;
                let le = (pchild.end_position().row + 1) as i32;
                out.push(ExtractedSymbol {
                    file_path: ctx.file_path.to_string(),
                    fqcn: fqcn.clone(),
                    simple_name: simple_name.clone(),
                    member_name: Some(nm_text.clone()),
                    kind: "field".to_string(),
                    signature: format!("private final {ty_text} {nm_text}"),
                    jvm_descriptor: None,
                    access_flags: Some(0x0002 | 0x0010),
                    super_fqcn: None,
                    interfaces: Vec::new(),
                    annotations: Vec::new(),
                    line_start: Some(ls),
                    line_end: Some(le),
                    javadoc: None,
                });
            }
        }
    }

    if let Some(body) = body_node {
        extract_body_members(ctx, body, &fqcn, &simple_name, out);
    }
}

fn extract_body_members(
    ctx: &ExtractionContext<'_>,
    body: Node<'_>,
    owner_fqcn: &str,
    owner_simple: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        match child.kind() {
            "class_declaration" => {
                extract_type_decl(ctx, child, "class", Some(owner_fqcn), out);
            }
            "interface_declaration" => {
                extract_type_decl(ctx, child, "interface", Some(owner_fqcn), out);
            }
            "record_declaration" => {
                extract_type_decl(ctx, child, "record", Some(owner_fqcn), out);
            }
            "enum_declaration" => {
                extract_type_decl(ctx, child, "enum", Some(owner_fqcn), out);
            }
            "annotation_type_declaration" => {
                extract_type_decl(ctx, child, "annotation", Some(owner_fqcn), out);
            }
            "enum_body_declarations" => {
                extract_body_members(ctx, child, owner_fqcn, owner_simple, out);
            }
            "enum_constant" => {
                if let Some(nm) = child.child_by_field_name("name") {
                    let name = node_text(nm, ctx.bytes).trim().to_string();
                    let javadoc = find_preceding_javadoc(child, ctx.source, ctx.bytes);
                    out.push(ExtractedSymbol {
                        file_path: ctx.file_path.to_string(),
                        fqcn: owner_fqcn.to_string(),
                        simple_name: owner_simple.to_string(),
                        member_name: Some(name.clone()),
                        kind: "field".to_string(),
                        signature: format!("public static final {owner_simple} {name}"),
                        jvm_descriptor: None,
                        access_flags: Some(0x0001 | 0x0008 | 0x0010 | 0x4000),
                        super_fqcn: None,
                        interfaces: Vec::new(),
                        annotations: Vec::new(),
                        line_start: Some((child.start_position().row + 1) as i32),
                        line_end: Some((child.end_position().row + 1) as i32),
                        javadoc,
                    });
                }
            }
            "field_declaration" | "constant_declaration" => {
                extract_field_decl(ctx, child, owner_fqcn, owner_simple, out);
            }
            "method_declaration" | "annotation_type_element_declaration" => {
                extract_method_decl(ctx, child, owner_fqcn, owner_simple, "method", out);
            }
            "constructor_declaration" | "compact_constructor_declaration" => {
                extract_method_decl(ctx, child, owner_fqcn, owner_simple, "constructor", out);
            }
            _ => {}
        }
    }
}

fn extract_field_decl(
    ctx: &ExtractionContext<'_>,
    node: Node<'_>,
    owner_fqcn: &str,
    owner_simple: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let (modifiers, annotations, access_flags) = extract_modifiers(node, ctx.bytes, false, "field");
    let javadoc = find_preceding_javadoc(node, ctx.source, ctx.bytes);
    let ty_text = node
        .child_by_field_name("type")
        .map(|n| collapse_whitespace(node_text(n, ctx.bytes)))
        .unwrap_or_default();
    let line_start = (node.start_position().row + 1) as i32;
    let line_end = (node.end_position().row + 1) as i32;

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "variable_declarator"
            && let Some(nm) = child.child_by_field_name("name")
        {
            let name = node_text(nm, ctx.bytes).trim().to_string();
            let prefix = if modifiers.is_empty() {
                String::new()
            } else {
                format!("{} ", modifiers.join(" "))
            };
            out.push(ExtractedSymbol {
                file_path: ctx.file_path.to_string(),
                fqcn: owner_fqcn.to_string(),
                simple_name: owner_simple.to_string(),
                member_name: Some(name.clone()),
                kind: "field".to_string(),
                signature: format!("{prefix}{ty_text} {name}"),
                jvm_descriptor: None,
                access_flags: Some(access_flags),
                super_fqcn: None,
                interfaces: Vec::new(),
                annotations: annotations.clone(),
                line_start: Some(line_start),
                line_end: Some(line_end),
                javadoc: javadoc.clone(),
            });
        }
    }
}

fn extract_method_decl(
    ctx: &ExtractionContext<'_>,
    node: Node<'_>,
    owner_fqcn: &str,
    owner_simple: &str,
    kind: &str,
    out: &mut Vec<ExtractedSymbol>,
) {
    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let raw_name = node_text(name_node, ctx.bytes).trim().to_string();
    let member_name = if kind == "constructor" {
        "<init>".to_string()
    } else {
        raw_name.clone()
    };

    let (modifiers, annotations, access_flags) = extract_modifiers(node, ctx.bytes, false, kind);
    let javadoc = find_preceding_javadoc(node, ctx.source, ctx.bytes);

    let body_node = node.child_by_field_name("body");
    let header_end = body_node
        .map(|b| b.start_byte())
        .unwrap_or_else(|| node.end_byte());
    let header_raw = ctx
        .source
        .get(node.start_byte()..header_end)
        .unwrap_or("")
        .trim_end_matches(';');
    let signature = collapse_whitespace(strip_annotations_from_header(header_raw, &modifiers));

    let line_start = (node.start_position().row + 1) as i32;
    let line_end = (node.end_position().row + 1) as i32;

    out.push(ExtractedSymbol {
        file_path: ctx.file_path.to_string(),
        fqcn: owner_fqcn.to_string(),
        simple_name: owner_simple.to_string(),
        member_name: Some(member_name),
        kind: kind.to_string(),
        signature,
        jvm_descriptor: None,
        access_flags: Some(access_flags),
        super_fqcn: None,
        interfaces: Vec::new(),
        annotations,
        line_start: Some(line_start),
        line_end: Some(line_end),
        javadoc,
    });
}

fn extract_type_list_fqcns(
    ctx: &ExtractionContext<'_>,
    node: Node<'_>,
    out: &mut Vec<String>,
) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "type_list" {
            extract_type_list_fqcns(ctx, child, out);
        } else if matches!(
            child.kind(),
            "type_identifier" | "generic_type" | "scoped_type_identifier"
        ) {
            let resolved = ctx.resolve_type_name(node_text(child, ctx.bytes));
            if !resolved.is_empty() {
                out.push(resolved);
            }
        }
    }
}

fn extract_modifiers(
    node: Node<'_>,
    bytes: &[u8],
    is_type: bool,
    kind: &str,
) -> (Vec<String>, Vec<String>, i32) {
    let mut modifiers = Vec::new();
    let mut annotations = Vec::new();
    let mut flags: i32 = 0;

    if is_type {
        match kind {
            "interface" => flags |= 0x0200 | 0x0400,
            "annotation" => flags |= 0x2000 | 0x0200 | 0x0400,
            "enum" => flags |= 0x4000,
            "record" => flags |= 0x0010,
            _ => {}
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "modifiers" {
            let mut mcur = child.walk();
            for mchild in child.children(&mut mcur) {
                match mchild.kind() {
                    "annotation" | "marker_annotation" => {
                        let raw = collapse_whitespace(node_text(mchild, bytes));
                        annotations.push(raw);
                    }
                    _ => {
                        let kw = node_text(mchild, bytes).trim().to_string();
                        if !kw.is_empty() {
                            match kw.as_str() {
                                "public" => flags |= 0x0001,
                                "private" => flags |= 0x0002,
                                "protected" => flags |= 0x0004,
                                "static" => flags |= 0x0008,
                                "final" => flags |= 0x0010,
                                "synchronized" => flags |= 0x0020,
                                "volatile" => flags |= 0x0040,
                                "transient" => flags |= 0x0080,
                                "native" => flags |= 0x0100,
                                "abstract" => flags |= 0x0400,
                                _ => {}
                            }
                            modifiers.push(kw);
                        }
                    }
                }
            }
        }
    }

    (modifiers, annotations, flags)
}

fn find_preceding_javadoc(node: Node<'_>, source: &str, _bytes: &[u8]) -> Option<String> {
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        match sib.kind() {
            "block_comment" => {
                let text = source.get(sib.start_byte()..sib.end_byte())?;
                if text.starts_with("/**") {
                    return Some(clean_javadoc(text));
                }
                return None;
            }
            "line_comment" => {
                prev = sib.prev_sibling();
            }
            _ => break,
        }
    }
    None
}

fn clean_javadoc(raw: &str) -> String {
    let inner = raw
        .trim()
        .strip_prefix("/**")
        .unwrap_or(raw)
        .strip_suffix("*/")
        .unwrap_or(raw);
    let lines: Vec<&str> = inner
        .lines()
        .map(|l| l.trim().trim_start_matches('*').trim())
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n")
}

fn strip_generics(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for ch in s.chars() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

fn strip_leading_annotations<'a>(raw: &'a str, modifiers: &[String], kind: &str) -> &'a str {
    let kw = match kind {
        "annotation" => "@interface",
        other => other,
    };
    if let Some(first_mod) = modifiers.first()
        && let Some(idx) = find_word_outside_parens(raw, first_mod)
    {
        return &raw[idx..];
    }
    if let Some(idx) = find_word_outside_parens(raw, kw) {
        return &raw[idx..];
    }
    raw
}

fn strip_annotations_from_header<'a>(raw: &'a str, modifiers: &[String]) -> &'a str {
    if let Some(first_mod) = modifiers.first()
        && let Some(idx) = find_word_outside_parens(raw, first_mod)
    {
        return &raw[idx..];
    }
    // Skip any leading @Annotation(...) tokens
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'@' {
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'.')
            {
                i += 1;
            }
            if i < bytes.len() && bytes[i] == b'(' {
                let mut depth = 0usize;
                let mut in_str = false;
                while i < bytes.len() {
                    let b = bytes[i];
                    if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
                        in_str = !in_str;
                    } else if !in_str {
                        if b == b'(' {
                            depth += 1;
                        } else if b == b')' {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                    }
                    i += 1;
                }
            }
        } else {
            break;
        }
    }
    &raw[i..]
}

fn find_word_outside_parens(haystack: &str, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            in_str = !in_str;
            i += 1;
            continue;
        }
        if !in_str {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth = depth.saturating_sub(1);
            } else if depth == 0 && haystack[i..].starts_with(needle) {
                let before_ok =
                    i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
                let after_idx = i + needle.len();
                let after_ok = after_idx >= bytes.len()
                    || !(bytes[after_idx].is_ascii_alphanumeric() || bytes[after_idx] == b'_');
                if before_ok && after_ok {
                    return Some(i);
                }
            }
        }
        i += 1;
    }
    None
}

pub fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn find_first_kind<'a>(node: Node<'a>, kinds: &[&str]) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if kinds.contains(&child.kind()) {
            return Some(child);
        }
    }
    None
}

pub fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}
