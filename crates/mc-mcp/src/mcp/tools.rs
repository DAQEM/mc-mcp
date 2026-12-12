use crate::db::{profiles, search};
use crate::engine::{self, diff, knot, validate};
use crate::mcp::extract_profile_slug;
use crate::workers::{WorkerPool, maven::MavenIndexRequest};
use mc_mcp_core::model::ProfileWithSources;
use rmcp::{
    ErrorData as McpError, RoleServer, ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct McMcpServer {
    worker: WorkerPool,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchSymbolsParams {
    /// Class name, FQCN, method/field name, or Javadoc search query.
    pub query: String,
    /// Optional tier filter: "workspace", "maven", or "vanilla".
    pub tier: Option<String>,
    /// Optional source origin filter (e.g. "minecraft" or "com.daqem.arc:arc-common").
    pub origin: Option<String>,
    /// Optional symbol kind filter: class, interface, record, enum, annotation, method, constructor, field.
    pub kind: Option<String>,
    /// Maximum results to return (default 20, max 100).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GetSourceParams {
    /// Fully qualified class name (e.g. "net.minecraft.world.level.Level").
    pub fqcn: String,
    /// Optional method, constructor ("<init>"), or field name to slice strictly to that member's span + Javadoc.
    pub member: Option<String>,
    /// Optional source origin to bypass default tier priority.
    pub source_origin: Option<String>,
    /// Optional 1-based start line.
    pub start_line: Option<u32>,
    /// Optional 1-based end line.
    pub end_line: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct InspectBytecodeParams {
    /// Fully qualified class name (e.g. "net.minecraft.world.entity.player.Player").
    pub fqcn: String,
    /// Optional source origin override.
    pub source_origin: Option<String>,
    /// Whether to include inherited non-private fields and methods from superclasses and interfaces (default false).
    pub include_inherited: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ValidateHooksParams {
    /// Optional loader filter: "common", "fabric", or "neoforge".
    pub loader: Option<String>,
    /// Optional source origin filter.
    pub origin: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct DiffVersionsParams {
    /// Source origin to diff: "minecraft" or Maven "group:artifact" (e.g. "com.daqem.arc:arc-common").
    pub origin: String,
    /// Baseline indexed version (e.g. "26.3").
    pub from_version: String,
    /// Target indexed version (e.g. "26.4").
    pub to_version: String,
    /// Optional Java package prefix filter (e.g. "net.minecraft.world.entity").
    pub package_filter: Option<String>,
    /// Whether to cross-reference breaking changes against hooks and workspace files in the active Profile (default true).
    pub check_profile_impact: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResolveKnotModulesParams {
    /// Optional specific service interface FQCN to inspect.
    pub service_fqcn: Option<String>,
    /// Optional loader filter: "common", "fabric", or "neoforge".
    pub loader: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SearchResourcesParams {
    /// Search query matching resource paths, lang keys, tags, recipes, or loot tables.
    pub query: String,
    /// Optional resource namespace filter (e.g. "minecraft", "nomi").
    pub namespace: Option<String>,
    /// Optional category filter: "lang", "tags", "recipe", "loot_table", "model", "blockstate", "other".
    pub category: Option<String>,
    /// Maximum results to return (default 30, max 100).
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SyncMavenArtifactParams {
    /// Repository name configured in mc-mcp (e.g. "daqem-releases", "daqem-snapshots", "neoforge", "fabric").
    pub repository_name: String,
    /// Maven groupId (e.g. "com.daqem.arc").
    pub group_id: String,
    /// Maven artifactId (e.g. "arc-common").
    pub artifact_id: String,
    /// Optional version; if omitted, resolves the latest version from the repository.
    pub version: Option<String>,
    /// Whether to attach the indexed artifact to the active Profile (default true).
    pub attach_to_profile: Option<bool>,
    /// Force re-indexing even if SHA-256 matches (default false).
    pub force: Option<bool>,
}

impl McMcpServer {
    pub fn new(worker: WorkerPool) -> Self {
        Self {
            worker,
            tool_router: Self::tool_router(),
        }
    }

    async fn resolve_active_profile(
        &self,
        context: &RequestContext<RoleServer>,
    ) -> Result<ProfileWithSources, CallToolResult> {
        let parts = context.extensions.get::<axum::http::request::Parts>();
        let requested_slug = extract_profile_slug(parts);

        match profiles::resolve_profile(&self.worker.pool, requested_slug.as_deref()).await {
            Ok(Some(p)) => Ok(p),
            Ok(None) => {
                let available = profiles::list_profiles(&self.worker.pool)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| {
                        format!(
                            "{} (mc {}{})",
                            p.profile.slug,
                            p.profile.mc_version,
                            if p.profile.is_default { ", default" } else { "" }
                        )
                    })
                    .collect::<Vec<_>>();
                let msg = match requested_slug {
                    Some(slug) => format!(
                        "Profile '{slug}' not found. Available profiles: {}",
                        if available.is_empty() {
                            "(none — create one via POST /api/profiles or the Web UI)".to_string()
                        } else {
                            available.join(", ")
                        }
                    ),
                    None => format!(
                        "No default profile is configured. Pass ?profile=<slug> or X-MC-MCP-Profile header. Available profiles: {}",
                        if available.is_empty() {
                            "(none)".to_string()
                        } else {
                            available.join(", ")
                        }
                    ),
                };
                Err(domain_error(msg))
            }
            Err(err) => Err(domain_error(format!("Failed to resolve profile: {err:#}"))),
        }
    }
}

#[tool_router]
impl McMcpServer {
    #[tool(
        description = "Ranked search for Java types, methods, constructors, and fields across the active Profile (workspace > maven > vanilla priority)."
    )]
    async fn search_symbols(
        &self,
        Parameters(params): Parameters<SearchSymbolsParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        let limit = params.limit.unwrap_or(20).clamp(1, 100);
        match search::search_symbols(
            &self.worker.pool,
            profile.profile.id,
            &params.query,
            params.tier.as_deref(),
            params.origin.as_deref(),
            params.kind.as_deref(),
            limit,
        )
        .await
        {
            Ok(hits) => {
                #[derive(Serialize)]
                struct CompactHit {
                    fqcn: String,
                    member_name: Option<String>,
                    kind: String,
                    signature: String,
                    jvm_descriptor: Option<String>,
                    source_tag: String,
                    file_path: String,
                    line_start: Option<i32>,
                    score: f64,
                }
                let payload = serde_json::json!({
                    "profile": profile.profile.slug,
                    "count": hits.len(),
                    "results": hits.into_iter().map(|h| CompactHit {
                        fqcn: h.fqcn,
                        member_name: h.member_name,
                        kind: h.kind,
                        signature: h.signature,
                        jvm_descriptor: h.jvm_descriptor,
                        source_tag: h.source_tag,
                        file_path: h.file_path,
                        line_start: h.line_start,
                        score: (h.score * 100.0).round() / 100.0,
                    }).collect::<Vec<_>>()
                });
                Ok(json_ok(&payload))
            }
            Err(err) => Ok(domain_error(format!("Symbol search failed: {err:#}"))),
        }
    }

    #[tool(
        description = "Read numbered Java source code for a class or specific member from workspace files or cached -sources.jar archives."
    )]
    async fn get_source(
        &self,
        Parameters(params): Parameters<GetSourceParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        match engine::load_class_source_code(
            &self.worker.pool,
            profile.profile.id,
            &params.fqcn,
            params.member.as_deref(),
            params.source_origin.as_deref(),
            params.start_line,
            params.end_line,
        )
        .await
        {
            Ok(res) => Ok(json_ok(&res)),
            Err(err) => Ok(domain_error(format!("Unable to load source: {err:#}"))),
        }
    }

    #[tool(
        description = "Inspect exact Java 25 JVM bytecode metadata: access flags, superclass, interfaces, record components, fields, and exact method/constructor JVM descriptors."
    )]
    async fn inspect_bytecode(
        &self,
        Parameters(params): Parameters<InspectBytecodeParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        let include_inherited = params.include_inherited.unwrap_or(false);
        match engine::load_class_bytecode(
            &self.worker.pool,
            profile.profile.id,
            &params.fqcn,
            params.source_origin.as_deref(),
            include_inherited,
        )
        .await
        {
            Ok(info) => Ok(json_ok(&info)),
            Err(err) => Ok(domain_error(format!("Unable to inspect bytecode: {err:#}"))),
        }
    }

    #[tool(
        description = "Validate Mixin (@Mixin/@Shadow/@Accessor/@Invoker/@Inject), Fabric Access Widener v2, and NeoForge Access Transformer hooks against Java 25 bytecode in the active Profile."
    )]
    async fn validate_hooks(
        &self,
        Parameters(params): Parameters<ValidateHooksParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        match validate::validate_profile_hooks(
            &self.worker.pool,
            profile.profile.id,
            &profile.profile.slug,
            params.loader.as_deref(),
            params.origin.as_deref(),
        )
        .await
        {
            Ok(report) => Ok(json_ok(&report)),
            Err(err) => Ok(domain_error(format!("Hook validation failed: {err:#}"))),
        }
    }

    #[tool(
        description = "Compute breaking API differences between two indexed versions of Minecraft or a Maven artifact, optionally highlighting impacted hooks and workspace files in the active Profile."
    )]
    async fn diff_versions(
        &self,
        Parameters(params): Parameters<DiffVersionsParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let check_impact = params.check_profile_impact.unwrap_or(true);
        let profile_id = if check_impact {
            self.resolve_active_profile(&context)
                .await
                .ok()
                .map(|p| p.profile.id)
        } else {
            None
        };
        match diff::diff_source_versions(
            &self.worker.pool,
            profile_id,
            &params.origin,
            &params.from_version,
            &params.to_version,
            params.package_filter.as_deref(),
            check_impact,
        )
        .await
        {
            Ok(report) => Ok(json_ok(&report)),
            Err(err) => Ok(domain_error(format!("Version diff failed: {err:#}"))),
        }
    }

    #[tool(
        description = "Resolve Knot ServiceLoader bindings, platform implementations, Fabric/NeoForge entrypoints, and multi-loader parity issues for the active Profile."
    )]
    async fn resolve_knot_modules(
        &self,
        Parameters(params): Parameters<ResolveKnotModulesParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        match knot::resolve_knot_modules(
            &self.worker.pool,
            profile.profile.id,
            &profile.profile.slug,
            &profile.profile.knot_config,
            params.service_fqcn.as_deref(),
            params.loader.as_deref(),
        )
        .await
        {
            Ok(report) => Ok(json_ok(&report)),
            Err(err) => Ok(domain_error(format!("Knot resolution failed: {err:#}"))),
        }
    }

    #[tool(
        description = "Search assets/ and data/ resources (lang keys, tags, recipes, loot tables, models, blockstates) across enabled sources in the active Profile."
    )]
    async fn search_resources(
        &self,
        Parameters(params): Parameters<SearchResourcesParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let profile = match self.resolve_active_profile(&context).await {
            Ok(p) => p,
            Err(res) => return Ok(res),
        };
        let limit = params.limit.unwrap_or(30).clamp(1, 100);
        match search::search_resources(
            &self.worker.pool,
            profile.profile.id,
            &params.query,
            params.namespace.as_deref(),
            params.category.as_deref(),
            limit,
        )
        .await
        {
            Ok(hits) => Ok(json_ok(&serde_json::json!({
                "profile": profile.profile.slug,
                "count": hits.len(),
                "resources": hits,
            }))),
            Err(err) => Ok(domain_error(format!("Resource search failed: {err:#}"))),
        }
    }

    #[tool(
        description = "Resolve latest version (if omitted) and enqueue asynchronous indexing of a Maven artifact (-sources.jar + .jar), optionally attaching it to the active Profile."
    )]
    async fn sync_maven_artifact(
        &self,
        Parameters(params): Parameters<SyncMavenArtifactParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let attach = params.attach_to_profile.unwrap_or(true);
        let mut profile_slugs = Vec::new();
        if attach {
            match self.resolve_active_profile(&context).await {
                Ok(p) => profile_slugs.push(p.profile.slug),
                Err(res) => return Ok(res),
            }
        }
        let req = MavenIndexRequest {
            repository_name: params.repository_name,
            group_id: params.group_id,
            artifact_id: params.artifact_id,
            version: params.version,
            profile_slugs,
            force: params.force.unwrap_or(false),
        };
        match self.worker.enqueue_maven_index(req).await {
            Ok(job) => Ok(json_ok(&serde_json::json!({
                "job_id": job.id,
                "status": job.status,
                "target_label": job.target_label,
                "message": job.message,
            }))),
            Err(err) => Ok(domain_error(format!(
                "Failed to enqueue Maven indexing: {err:#}"
            ))),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "mc-mcp",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(
                "Remote Minecraft 26.x dual-loader (Fabric + NeoForge + Knot) modding MCP server. \
                 Pass ?profile=<slug> or X-MC-MCP-Profile header to target a specific modding profile.",
            )
    }
}

fn json_ok<T: Serialize>(val: &T) -> CallToolResult {
    let text = serde_json::to_string_pretty(val).unwrap_or_else(|_| "{}".to_string());
    CallToolResult::success(vec![ContentBlock::text(text)])
}

fn domain_error(msg: String) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(msg)])
}
