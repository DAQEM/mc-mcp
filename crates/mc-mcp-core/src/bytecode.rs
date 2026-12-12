use crate::model::{
    BytecodeClassInfo, BytecodeMemberInfo, ExtractedSymbol, RecordComponentInfo,
    class_flags_to_modifiers, fqcn_to_simple_name, internal_to_fqcn, member_flags_to_modifiers,
};
use anyhow::{Context, Result};
use ristretto_classfile::{
    ClassAccessFlags, ClassFile, FieldAccessFlags, MethodAccessFlags, attributes::Attribute,
};

/// Inspect raw JVM `.class` bytes (up to Java 27, covering Minecraft 26.x Java 25)
/// into a rich `BytecodeClassInfo` structure.
pub fn inspect_class_bytes(bytes: &[u8]) -> Result<BytecodeClassInfo> {
    let cf = ClassFile::from_bytes(bytes).context("failed to parse JVM class file")?;
    let internal_name = cf
        .class_name()
        .context("missing this_class in constant pool")?
        .to_str_lossy()
        .into_owned();
    let fqcn = internal_to_fqcn(&internal_name);
    let simple_name = fqcn_to_simple_name(&fqcn);

    let super_fqcn = if cf.super_class != 0 {
        cf.constant_pool
            .try_get_class(cf.super_class)
            .ok()
            .map(|s| internal_to_fqcn(&s.to_str_lossy()))
    } else {
        None
    };

    let interfaces: Vec<String> = cf
        .interfaces
        .iter()
        .filter_map(|&idx| {
            cf.constant_pool
                .try_get_class(idx)
                .ok()
                .map(|s| internal_to_fqcn(&s.to_str_lossy()))
        })
        .collect();

    let mut record_components = Vec::new();
    let mut has_record_attr = false;
    for attr in &cf.attributes {
        if let Attribute::Record { records, .. } = attr {
            has_record_attr = true;
            for rec in records {
                let name = cf
                    .constant_pool
                    .try_get_utf8(rec.name_index)
                    .map(|s| s.to_str_lossy().into_owned())
                    .unwrap_or_default();
                let descriptor = cf
                    .constant_pool
                    .try_get_utf8(rec.descriptor_index)
                    .map(|s| s.to_str_lossy().into_owned())
                    .unwrap_or_default();
                let signature = rec.attributes.iter().find_map(|a| {
                    if let Attribute::Signature {
                        signature_index, ..
                    } = a
                    {
                        cf.constant_pool
                            .try_get_utf8(*signature_index)
                            .ok()
                            .map(|s| s.to_str_lossy().into_owned())
                    } else {
                        None
                    }
                });
                record_components.push(RecordComponentInfo {
                    name,
                    descriptor,
                    signature,
                });
            }
        }
    }

    let kind = classify_class_kind(cf.access_flags, super_fqcn.as_deref(), has_record_attr);
    let access_flags = i32::from(cf.access_flags.bits());
    let modifiers = class_flags_to_modifiers(access_flags);

    let mut fields = Vec::with_capacity(cf.fields.len());
    for field in &cf.fields {
        let name = cf
            .constant_pool
            .try_get_utf8(field.name_index)
            .map(|s| s.to_str_lossy().into_owned())
            .unwrap_or_default();
        let descriptor = cf
            .constant_pool
            .try_get_utf8(field.descriptor_index)
            .map(|s| s.to_str_lossy().into_owned())
            .unwrap_or_default();
        let flags = i32::from(field.access_flags.bits());
        let mods = member_flags_to_modifiers(flags, false);
        let signature = format_field_signature(&mods, &descriptor, &name);
        fields.push(BytecodeMemberInfo {
            name,
            kind: "field".to_string(),
            descriptor,
            access_flags: flags,
            modifiers: mods,
            signature,
            declared_in: fqcn.clone(),
        });
    }

    let mut methods = Vec::with_capacity(cf.methods.len());
    for method in &cf.methods {
        let name = cf
            .constant_pool
            .try_get_utf8(method.name_index)
            .map(|s| s.to_str_lossy().into_owned())
            .unwrap_or_default();
        let descriptor = cf
            .constant_pool
            .try_get_utf8(method.descriptor_index)
            .map(|s| s.to_str_lossy().into_owned())
            .unwrap_or_default();
        let flags = i32::from(method.access_flags.bits());
        let mods = member_flags_to_modifiers(flags, true);
        let mkind = if name == "<init>" {
            "constructor"
        } else {
            "method"
        };
        let signature = format_method_signature(&mods, &simple_name, &name, &descriptor);
        methods.push(BytecodeMemberInfo {
            name,
            kind: mkind.to_string(),
            descriptor,
            access_flags: flags,
            modifiers: mods,
            signature,
            declared_in: fqcn.clone(),
        });
    }

    let major = cf.version.major();
    let minor = cf.version.minor();
    let java_version_label = major_to_java_version_label(major);

    Ok(BytecodeClassInfo {
        fqcn,
        internal_name,
        simple_name,
        kind: kind.to_string(),
        major_version: major,
        minor_version: minor,
        java_version_label,
        access_flags,
        modifiers,
        super_fqcn,
        interfaces,
        record_components,
        fields,
        methods,
    })
}

/// Parse JVM `.class` bytes into flat `ExtractedSymbol` rows (class + fields + methods/constructors).
pub fn parse_class_bytes_to_symbols(
    bytes: &[u8],
    default_file_path: &str,
) -> Result<Vec<ExtractedSymbol>> {
    let info = inspect_class_bytes(bytes)?;
    let mut out = Vec::with_capacity(1 + info.fields.len() + info.methods.len());

    let mut type_sig = String::new();
    for m in &info.modifiers {
        if m != "interface" && m != "@interface" && m != "enum" && m != "synthetic" {
            type_sig.push_str(m);
            type_sig.push(' ');
        }
    }
    match info.kind.as_str() {
        "annotation" => type_sig.push_str("@interface "),
        other => {
            type_sig.push_str(other);
            type_sig.push(' ');
        }
    }
    type_sig.push_str(&info.simple_name);
    if !info.record_components.is_empty() {
        type_sig.push('(');
        let parts: Vec<String> = info
            .record_components
            .iter()
            .map(|c| format!("{} {}", decode_field_descriptor(&c.descriptor), c.name))
            .collect();
        type_sig.push_str(&parts.join(", "));
        type_sig.push(')');
    }
    if let Some(sup) = &info.super_fqcn
        && sup != "java.lang.Object"
        && sup != "java.lang.Record"
        && sup != "java.lang.Enum"
    {
        type_sig.push_str(" extends ");
        type_sig.push_str(sup);
    }
    if !info.interfaces.is_empty() {
        let kw = if info.kind == "interface" {
            " extends "
        } else {
            " implements "
        };
        type_sig.push_str(kw);
        type_sig.push_str(&info.interfaces.join(", "));
    }

    // Derive source file path from class FQCN (strip inner class suffix for top-level .java path)
    let top_level_internal = info
        .internal_name
        .split('$')
        .next()
        .unwrap_or(&info.internal_name);
    let guessed_java_path = if default_file_path.is_empty() {
        format!("{top_level_internal}.java")
    } else {
        default_file_path.to_string()
    };

    out.push(ExtractedSymbol {
        file_path: guessed_java_path.clone(),
        fqcn: info.fqcn.clone(),
        simple_name: info.simple_name.clone(),
        member_name: None,
        kind: info.kind.clone(),
        signature: type_sig,
        jvm_descriptor: Some(format!("L{};", info.internal_name)),
        access_flags: Some(info.access_flags),
        super_fqcn: info.super_fqcn.clone(),
        interfaces: info.interfaces.clone(),
        annotations: Vec::new(),
        line_start: None,
        line_end: None,
        javadoc: None,
    });

    for f in info.fields {
        // Skip synthetic compiler-generated fields unless needed? Keep synthetic flag in access_flags, skip $SwitchMap etc.
        if (f.access_flags & i32::from(FieldAccessFlags::SYNTHETIC.bits())) != 0
            && f.name.starts_with('$')
        {
            continue;
        }
        out.push(ExtractedSymbol {
            file_path: guessed_java_path.clone(),
            fqcn: info.fqcn.clone(),
            simple_name: info.simple_name.clone(),
            member_name: Some(f.name),
            kind: "field".to_string(),
            signature: f.signature,
            jvm_descriptor: Some(f.descriptor),
            access_flags: Some(f.access_flags),
            super_fqcn: None,
            interfaces: Vec::new(),
            annotations: Vec::new(),
            line_start: None,
            line_end: None,
            javadoc: None,
        });
    }

    for m in info.methods {
        // Skip synthetic lambda methods to keep index clean, but keep bridge/normal methods & <init>/<clinit>
        if (m.access_flags & i32::from(MethodAccessFlags::SYNTHETIC.bits())) != 0
            && m.name.starts_with("lambda$")
        {
            continue;
        }
        out.push(ExtractedSymbol {
            file_path: guessed_java_path.clone(),
            fqcn: info.fqcn.clone(),
            simple_name: info.simple_name.clone(),
            member_name: Some(m.name),
            kind: m.kind,
            signature: m.signature,
            jvm_descriptor: Some(m.descriptor),
            access_flags: Some(m.access_flags),
            super_fqcn: None,
            interfaces: Vec::new(),
            annotations: Vec::new(),
            line_start: None,
            line_end: None,
            javadoc: None,
        });
    }

    Ok(out)
}

fn classify_class_kind(
    flags: ClassAccessFlags,
    super_fqcn: Option<&str>,
    has_record_attr: bool,
) -> &'static str {
    if flags.contains(ClassAccessFlags::ANNOTATION) {
        "annotation"
    } else if flags.contains(ClassAccessFlags::INTERFACE) {
        "interface"
    } else if flags.contains(ClassAccessFlags::ENUM) {
        "enum"
    } else if has_record_attr || super_fqcn == Some("java.lang.Record") {
        "record"
    } else {
        "class"
    }
}

pub fn major_to_java_version_label(major: u16) -> String {
    if major >= 45 {
        format!("Java {}", major.saturating_sub(44))
    } else {
        format!("major {major}")
    }
}

/// Decode a single JVM field descriptor into a readable Java type name.
pub fn decode_field_descriptor(desc: &str) -> String {
    decode_type_prefix(desc)
        .map(|(ty, _)| ty)
        .unwrap_or_else(|| desc.to_string())
}

fn decode_type_prefix(s: &str) -> Option<(String, &str)> {
    let mut chars = s.chars();
    let first = chars.next()?;
    let rest = chars.as_str();
    match first {
        'B' => Some(("byte".to_string(), rest)),
        'C' => Some(("char".to_string(), rest)),
        'D' => Some(("double".to_string(), rest)),
        'F' => Some(("float".to_string(), rest)),
        'I' => Some(("int".to_string(), rest)),
        'J' => Some(("long".to_string(), rest)),
        'S' => Some(("short".to_string(), rest)),
        'Z' => Some(("boolean".to_string(), rest)),
        'V' => Some(("void".to_string(), rest)),
        '[' => {
            let (inner, rem) = decode_type_prefix(rest)?;
            Some((format!("{inner}[]"), rem))
        }
        'L' => {
            let semi = rest.find(';')?;
            let internal = &rest[..semi];
            let rem = &rest[semi + 1..];
            let fqcn = internal_to_fqcn(internal);
            let short = fqcn_to_simple_name(&fqcn);
            Some((short, rem))
        }
        _ => None,
    }
}

pub fn decode_method_descriptor(desc: &str) -> Option<(Vec<String>, String)> {
    let after_open = desc.strip_prefix('(')?;
    let close_idx = after_open.find(')')?;
    let mut params_str = &after_open[..close_idx];
    let ret_str = &after_open[close_idx + 1..];
    let mut params = Vec::new();
    while !params_str.is_empty() {
        let (ty, rem) = decode_type_prefix(params_str)?;
        params.push(ty);
        params_str = rem;
    }
    let (ret, _) = decode_type_prefix(ret_str)?;
    Some((params, ret))
}

fn format_field_signature(mods: &[String], descriptor: &str, name: &str) -> String {
    let prefix = if mods.is_empty() {
        String::new()
    } else {
        format!("{} ", mods.join(" "))
    };
    format!("{prefix}{} {name}", decode_field_descriptor(descriptor))
}

fn format_method_signature(
    mods: &[String],
    class_simple_name: &str,
    name: &str,
    descriptor: &str,
) -> String {
    let prefix = if mods.is_empty() {
        String::new()
    } else {
        format!("{} ", mods.join(" "))
    };
    if let Some((params, ret)) = decode_method_descriptor(descriptor) {
        if name == "<init>" {
            format!("{prefix}{class_simple_name}({})", params.join(", "))
        } else if name == "<clinit>" {
            "static {}".to_string()
        } else {
            format!("{prefix}{ret} {name}({})", params.join(", "))
        }
    } else {
        format!("{prefix}{name}{descriptor}")
    }
}
