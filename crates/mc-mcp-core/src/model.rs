use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub const PRIORITY_WORKSPACE: i32 = 100;
pub const PRIORITY_MAVEN: i32 = 50;
pub const PRIORITY_VANILLA: i32 = 10;

pub fn default_priority_for_tier(tier: &str) -> i32 {
    match tier {
        "workspace" => PRIORITY_WORKSPACE,
        "maven" => PRIORITY_MAVEN,
        "vanilla" => PRIORITY_VANILLA,
        _ => PRIORITY_MAVEN,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex::encode(hasher.finalize())
}

pub fn internal_to_fqcn(internal: &str) -> String {
    internal.trim().replace('/', ".")
}

pub fn fqcn_to_internal(fqcn: &str) -> String {
    fqcn.trim().replace('.', "/")
}

pub fn fqcn_to_simple_name(fqcn: &str) -> String {
    let after_pkg = fqcn.rsplit('.').next().unwrap_or(fqcn);
    after_pkg.rsplit('$').next().unwrap_or(after_pkg).to_string()
}

pub fn infer_loader_from_str(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    if lower.contains("neoforge") || lower.contains("accesstransformer.cfg") {
        "neoforge".to_string()
    } else if lower.contains("fabric") || lower.ends_with(".accesswidener") {
        "fabric".to_string()
    } else if lower.contains("common") {
        "common".to_string()
    } else {
        "unknown".to_string()
    }
}

/// Extracted symbol produced by AST or bytecode parsers before persistence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedSymbol {
    pub file_path: String,
    pub fqcn: String,
    pub simple_name: String,
    pub member_name: Option<String>,
    /// One of: class, interface, record, enum, annotation, method, constructor, field
    pub kind: String,
    pub signature: String,
    pub jvm_descriptor: Option<String>,
    pub access_flags: Option<i32>,
    pub super_fqcn: Option<String>,
    pub interfaces: Vec<String>,
    pub annotations: Vec<String>,
    pub line_start: Option<i32>,
    pub line_end: Option<i32>,
    pub javadoc: Option<String>,
}

/// Extracted hook (Mixin, Access Widener, Access Transformer, ServiceLoader, Loader Entrypoint).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtractedHook {
    /// One of: mixin, access_widener, access_transformer, service_loader, loader_entrypoint
    pub hook_kind: String,
    /// One of: common, fabric, neoforge, unknown
    pub loader: String,
    pub file_path: String,
    pub line: i32,
    pub target_fqcn: String,
    pub target_member: Option<String>,
    pub target_descriptor: Option<String>,
    pub raw_spec: String,
    pub metadata: serde_json::Value,
}

/// Extracted resource entry under assets/ or data/.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExtractedResource {
    pub namespace: String,
    /// One of: lang, tags, recipe, loot_table, model, blockstate, other
    pub category: String,
    pub resource_path: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordComponentInfo {
    pub name: String,
    pub descriptor: String,
    pub signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BytecodeMemberInfo {
    pub name: String,
    pub kind: String,
    pub descriptor: String,
    pub access_flags: i32,
    pub modifiers: Vec<String>,
    pub signature: String,
    pub declared_in: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BytecodeClassInfo {
    pub fqcn: String,
    pub internal_name: String,
    pub simple_name: String,
    pub kind: String,
    pub major_version: u16,
    pub minor_version: u16,
    pub java_version_label: String,
    pub access_flags: i32,
    pub modifiers: Vec<String>,
    pub super_fqcn: Option<String>,
    pub interfaces: Vec<String>,
    pub record_components: Vec<RecordComponentInfo>,
    pub fields: Vec<BytecodeMemberInfo>,
    pub methods: Vec<BytecodeMemberInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnotConfig {
    #[serde(default = "default_true")]
    pub service_loader_discovery: bool,
    #[serde(default)]
    pub platform_annotations: Vec<String>,
    #[serde(default = "default_module_names")]
    pub module_names: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn default_module_names() -> Vec<String> {
    vec![
        "common".to_string(),
        "fabric".to_string(),
        "neoforge".to_string(),
    ]
}

impl Default for KnotConfig {
    fn default() -> Self {
        Self {
            service_loader_discovery: true,
            platform_annotations: Vec::new(),
            module_names: default_module_names(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepositoryRecord {
    pub id: i32,
    pub name: String,
    pub base_url: String,
    pub repository_path: String,
    pub repo_type: String,
    pub auto_index_groups: serde_json::Value,
    #[serde(skip_serializing)]
    pub auth_header: Option<String>,
    pub has_auth: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceRecord {
    pub id: i32,
    pub tier: String,
    pub origin: String,
    pub version: String,
    pub repository_id: Option<i32>,
    pub status: String,
    pub enabled: bool,
    pub sha256: String,
    pub sources_jar_path: Option<String>,
    pub binary_jar_path: Option<String>,
    pub symbol_count: i32,
    pub error_message: Option<String>,
    pub indexed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileRecord {
    pub id: i32,
    pub slug: String,
    pub display_name: String,
    pub mc_version: String,
    pub is_default: bool,
    pub knot_config: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSourceEntry {
    pub source_id: i32,
    pub priority: i32,
    pub tier: String,
    pub origin: String,
    pub version: String,
    pub status: String,
    pub enabled: bool,
    pub symbol_count: i32,
    pub sources_jar_path: Option<String>,
    pub binary_jar_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileWithSources {
    #[serde(flatten)]
    pub profile: ProfileRecord,
    pub sources: Vec<ProfileSourceEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolSearchHit {
    pub id: i64,
    pub source_id: i32,
    pub source_tier: String,
    pub source_origin: String,
    pub source_version: String,
    pub source_tag: String,
    pub priority: i32,
    pub file_path: String,
    pub fqcn: String,
    pub simple_name: String,
    pub member_name: Option<String>,
    pub kind: String,
    pub signature: String,
    pub jvm_descriptor: Option<String>,
    pub access_flags: Option<i32>,
    pub super_fqcn: Option<String>,
    pub interfaces: serde_json::Value,
    pub annotations: serde_json::Value,
    pub line_start: Option<i32>,
    pub line_end: Option<i32>,
    pub javadoc: Option<String>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResourceSearchHit {
    pub id: i64,
    pub source_id: i32,
    pub source_tag: String,
    pub namespace: String,
    pub category: String,
    pub resource_path: String,
    pub keys: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: Uuid,
    pub job_type: String,
    pub target_label: String,
    pub status: String,
    pub progress_pct: i16,
    pub message: String,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiTokenRecord {
    pub id: i32,
    pub name: String,
    pub token_prefix: String,
    #[serde(default)]
    pub token: Option<String>,
    pub scopes: serde_json::Value,
    pub last_used_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceFileUpsert {
    pub path: String,
    pub sha256: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSyncPayload {
    pub module: String,
    #[serde(default)]
    pub upserts: Vec<WorkspaceFileUpsert>,
    #[serde(default)]
    pub deletes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookDiagnostic {
    pub severity: String,
    pub hook_kind: String,
    pub loader: String,
    pub file_path: String,
    pub line: i32,
    pub target_fqcn: String,
    pub message: String,
    pub suggested_matches: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationReport {
    pub profile_slug: String,
    pub total_hooks: usize,
    pub passed: usize,
    pub warnings: usize,
    pub errors: usize,
    pub diagnostics: Vec<HookDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnotServiceBinding {
    pub service_fqcn: String,
    pub common_declared: bool,
    pub fabric_impls: Vec<KnotImplRef>,
    pub neoforge_impls: Vec<KnotImplRef>,
    pub common_impls: Vec<KnotImplRef>,
    pub parity_ok: bool,
    pub missing_loaders: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnotImplRef {
    pub impl_fqcn: String,
    pub loader: String,
    pub source_tag: String,
    pub file_path: String,
    pub via: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnotIssue {
    pub severity: String,
    pub loader: String,
    pub message: String,
    pub file_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnotReport {
    pub profile_slug: String,
    pub services: Vec<KnotServiceBinding>,
    pub entrypoints: Vec<KnotImplRef>,
    pub platform_annotated: Vec<KnotImplRef>,
    pub issues: Vec<KnotIssue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffMemberChange {
    pub fqcn: String,
    pub member_name: String,
    pub kind: String,
    pub old_descriptor: Option<String>,
    pub new_descriptor: Option<String>,
    pub old_visibility: Option<String>,
    pub new_visibility: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffImpactItem {
    pub severity: String,
    pub reason: String,
    pub symbol: String,
    pub file_path: String,
    pub line: Option<i32>,
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffReport {
    pub origin: String,
    pub from_version: String,
    pub to_version: String,
    pub package_filter: Option<String>,
    pub removed_types: Vec<String>,
    pub added_types: Vec<String>,
    pub removed_members: Vec<DiffMemberChange>,
    pub changed_descriptors: Vec<DiffMemberChange>,
    pub changed_visibility: Vec<DiffMemberChange>,
    pub profile_impacts: Vec<DiffImpactItem>,
}

/// Convert JVM class access flags to human-readable modifiers.
pub fn class_flags_to_modifiers(flags: i32) -> Vec<String> {
    let mut out = Vec::new();
    if flags & 0x0001 != 0 {
        out.push("public".into());
    }
    if flags & 0x0002 != 0 {
        out.push("private".into());
    }
    if flags & 0x0004 != 0 {
        out.push("protected".into());
    }
    if flags & 0x0008 != 0 {
        out.push("static".into());
    }
    if flags & 0x0010 != 0 {
        out.push("final".into());
    }
    if flags & 0x0400 != 0 {
        out.push("abstract".into());
    }
    if flags & 0x0200 != 0 {
        out.push("interface".into());
    }
    if flags & 0x2000 != 0 {
        out.push("@interface".into());
    }
    if flags & 0x4000 != 0 {
        out.push("enum".into());
    }
    if flags & 0x1000 != 0 {
        out.push("synthetic".into());
    }
    out
}

/// Convert JVM member (field/method) access flags to human-readable modifiers.
pub fn member_flags_to_modifiers(flags: i32, is_method: bool) -> Vec<String> {
    let mut out = Vec::new();
    if flags & 0x0001 != 0 {
        out.push("public".into());
    } else if flags & 0x0002 != 0 {
        out.push("private".into());
    } else if flags & 0x0004 != 0 {
        out.push("protected".into());
    }
    if flags & 0x0008 != 0 {
        out.push("static".into());
    }
    if flags & 0x0010 != 0 {
        out.push("final".into());
    }
    if is_method {
        if flags & 0x0020 != 0 {
            out.push("synchronized".into());
        }
        if flags & 0x0100 != 0 {
            out.push("native".into());
        }
        if flags & 0x0400 != 0 {
            out.push("abstract".into());
        }
    } else {
        if flags & 0x0040 != 0 {
            out.push("volatile".into());
        }
        if flags & 0x0080 != 0 {
            out.push("transient".into());
        }
    }
    if flags & 0x1000 != 0 {
        out.push("synthetic".into());
    }
    out
}

pub fn visibility_label(flags: Option<i32>) -> String {
    match flags {
        Some(f) if f & 0x0001 != 0 => "public".into(),
        Some(f) if f & 0x0004 != 0 => "protected".into(),
        Some(f) if f & 0x0002 != 0 => "private".into(),
        Some(_) => "package-private".into(),
        None => "unknown".into(),
    }
}
