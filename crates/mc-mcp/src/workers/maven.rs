use crate::db::{jobs, profiles, sources};
use crate::workers::{JobCancelToken, WorkerPool};
use anyhow::{Context, Result, anyhow, bail};
use mc_mcp_core::{
    bytecode::parse_class_bytes_to_symbols,
    hooks::{
        extract_mixin_hooks_from_java, parse_access_transformer, parse_access_widener,
        parse_mixin_config_json, parse_service_loader_file,
    },
    java_ast::parse_java_source,
    loader_meta::{parse_fabric_mod_json, parse_neoforge_mods_toml},
    model::{
        ExtractedHook, ExtractedResource, ExtractedSymbol, PRIORITY_MAVEN, RepositoryRecord,
        SourceRecord, infer_loader_from_str,
    },
    resources::extract_resource_from_file,
};
use quick_xml::Reader;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MavenIndexRequest {
    pub repository_name: String,
    pub group_id: String,
    pub artifact_id: String,
    pub version: Option<String>,
    #[serde(default)]
    pub profile_slugs: Vec<String>,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MavenBrowseEntry {
    pub name: String,
    pub entry_type: String,
    pub path: String,
    pub content_length: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MavenBrowseResult {
    pub repository: String,
    pub path: String,
    pub entries: Vec<MavenBrowseEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MavenVersionsResult {
    pub repository: String,
    pub group_id: String,
    pub artifact_id: String,
    pub versions: Vec<String>,
    pub latest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReposiliteDetailsResponse {
    #[serde(default)]
    files: Vec<ReposiliteFile>,
}

#[derive(Debug, Deserialize)]
struct ReposiliteFile {
    name: String,
    #[serde(rename = "type")]
    file_type: String,
    #[serde(rename = "contentLength")]
    content_length: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ReposiliteVersionsResponse {
    #[serde(default)]
    versions: Vec<String>,
}

pub fn repo_root_url(repo: &RepositoryRecord) -> String {
    let base = repo.base_url.trim_end_matches('/');
    let path = repo.repository_path.trim_matches('/');
    if path.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{path}")
    }
}

fn apply_repo_auth(
    req: reqwest::RequestBuilder,
    repo: &RepositoryRecord,
) -> reqwest::RequestBuilder {
    if let Some(auth) = &repo.auth_header
        && !auth.trim().is_empty()
    {
        req.header(reqwest::header::AUTHORIZATION, auth.trim())
    } else {
        req
    }
}

/// Browse a Reposilite repository directory tree via `GET {base_url}/api/maven/details/{repository_path}/{path}`.
pub async fn browse_repository(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    subpath: &str,
) -> Result<MavenBrowseResult> {
    let clean_sub = subpath.trim_matches('/');
    let repo_seg = repo.repository_path.trim_matches('/');
    let mut url = format!("{}/api/maven/details", repo.base_url.trim_end_matches('/'));
    if !repo_seg.is_empty() {
        url.push('/');
        url.push_str(repo_seg);
    }
    if !clean_sub.is_empty() {
        url.push('/');
        url.push_str(clean_sub);
    }

    let resp = apply_repo_auth(http.get(&url), repo)
        .send()
        .await
        .with_context(|| format!("failed to query Reposilite details at {url}"))?;

    if !resp.status().is_success() {
        bail!(
            "repository browse returned HTTP {} for {}",
            resp.status(),
            url
        );
    }

    let details: ReposiliteDetailsResponse = resp
        .json()
        .await
        .context("failed to decode Reposilite details JSON")?;

    let entries = details
        .files
        .into_iter()
        .map(|f| {
            let full_path = if clean_sub.is_empty() {
                f.name.clone()
            } else {
                format!("{clean_sub}/{}", f.name)
            };
            MavenBrowseEntry {
                name: f.name,
                entry_type: if f.file_type.eq_ignore_ascii_case("DIRECTORY") {
                    "directory".to_string()
                } else {
                    "file".to_string()
                },
                path: full_path,
                content_length: f.content_length,
            }
        })
        .collect();

    Ok(MavenBrowseResult {
        repository: repo.name.clone(),
        path: clean_sub.to_string(),
        entries,
    })
}

/// List available versions for a Maven artifact using Reposilite `/api/maven/versions/...`
/// when `repo_type == "reposilite"`, with automatic fallback to `maven-metadata.xml`.
pub async fn list_artifact_versions(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    group_id: &str,
    artifact_id: &str,
) -> Result<MavenVersionsResult> {
    let group_path = group_id.trim().replace('.', "/");
    let artifact = artifact_id.trim();

    if repo.repo_type == "reposilite" {
        let repo_seg = repo.repository_path.trim_matches('/');
        let mut url = format!("{}/api/maven/versions", repo.base_url.trim_end_matches('/'));
        if !repo_seg.is_empty() {
            url.push('/');
            url.push_str(repo_seg);
        }
        url.push('/');
        url.push_str(&group_path);
        url.push('/');
        url.push_str(artifact);

        if let Ok(resp) = apply_repo_auth(http.get(&url), repo).send().await
            && resp.status().is_success()
            && let Ok(parsed) = resp.json::<ReposiliteVersionsResponse>().await
        {
            let latest = parsed.versions.last().cloned();
            return Ok(MavenVersionsResult {
                repository: repo.name.clone(),
                group_id: group_id.to_string(),
                artifact_id: artifact_id.to_string(),
                versions: parsed.versions,
                latest,
            });
        }
    }

    // Standard Maven fallback: maven-metadata.xml
    let meta_url = format!(
        "{}/{}/{}/maven-metadata.xml",
        repo_root_url(repo),
        group_path,
        artifact
    );
    let resp = apply_repo_auth(http.get(&meta_url), repo)
        .send()
        .await
        .with_context(|| format!("failed to fetch {meta_url}"))?;
    if !resp.status().is_success() {
        bail!("maven-metadata.xml returned HTTP {} for {}", resp.status(), meta_url);
    }
    let xml = resp.text().await?;
    let (versions, latest) = parse_maven_metadata_xml(&xml)?;
    Ok(MavenVersionsResult {
        repository: repo.name.clone(),
        group_id: group_id.to_string(),
        artifact_id: artifact_id.to_string(),
        versions,
        latest,
    })
}

pub fn parse_maven_metadata_xml(xml: &str) -> Result<(Vec<String>, Option<String>)> {
    let mut reader = Reader::from_str(xml);
    let mut versions = Vec::new();
    let mut release: Option<String> = None;
    let mut latest: Option<String> = None;
    let mut current_tag = String::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                current_tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
            }
            Ok(Event::Text(t)) => {
                let text = t.unescape().unwrap_or_default().trim().to_string();
                if text.is_empty() {
                    continue;
                }
                match current_tag.as_str() {
                    "version" => versions.push(text),
                    "release" => release = Some(text),
                    "latest" => latest = Some(text),
                    _ => {}
                }
            }
            Ok(Event::End(_)) => current_tag.clear(),
            Ok(Event::Eof) => break,
            Err(e) => bail!("failed to parse maven-metadata.xml: {e}"),
            _ => {}
        }
        buf.clear();
    }

    let resolved_latest = release.or(latest).or_else(|| versions.last().cloned());
    Ok((versions, resolved_latest))
}

/// Download, cache, and index a Maven artifact (`-sources.jar` + optional `.jar`).
/// Returns `(SourceRecord, bool)` where the bool indicates whether indexing was skipped due to unchanged SHA-256.
pub async fn run_maven_index(
    worker: &WorkerPool,
    job_id: Uuid,
    req: &MavenIndexRequest,
) -> Result<(SourceRecord, bool)> {
    run_maven_index_cancellable(worker, job_id, req, &JobCancelToken::new()).await
}

pub async fn run_maven_index_cancellable(
    worker: &WorkerPool,
    job_id: Uuid,
    req: &MavenIndexRequest,
    cancel: &JobCancelToken,
) -> Result<(SourceRecord, bool)> {
    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        5,
        &format!("Resolving repository '{}'", req.repository_name),
    )
    .await?;

    let repo = sources::get_repository_by_name(&worker.pool, &req.repository_name)
        .await?
        .ok_or_else(|| anyhow!("repository '{}' not found", req.repository_name))?;

    let version = match req.version.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => v.to_string(),
        None => {
            jobs::update_job_progress(
                &worker.pool,
                &worker.bus,
                job_id,
                "running",
                10,
                &format!("Resolving latest version for {}:{}", req.group_id, req.artifact_id),
            )
            .await?;
            let versions =
                list_artifact_versions(&worker.http, &repo, &req.group_id, &req.artifact_id)
                    .await?;
            versions.latest.ok_or_else(|| {
                anyhow!(
                    "no versions found for {}:{} in {}",
                    req.group_id,
                    req.artifact_id,
                    repo.name
                )
            })?
        }
    };

    let origin = format!("{}:{}", req.group_id.trim(), req.artifact_id.trim());
    let group_path = req.group_id.trim().replace('.', "/");
    let artifact = req.artifact_id.trim();

    worker.set_active_source_key(job_id, "maven", &origin, &version);

    let existing = sources::get_source_by_key(&worker.pool, "maven", &origin, &version).await?;
    let source = sources::upsert_source(
        &worker.pool,
        "maven",
        &origin,
        &version,
        Some(repo.id),
        "indexing",
    )
    .await?;

    let cache_dir = worker
        .data_dir
        .join("cache")
        .join("maven")
        .join(&repo.name)
        .join(&group_path)
        .join(artifact)
        .join(&version);
    tokio::fs::create_dir_all(&cache_dir)
        .await
        .with_context(|| format!("failed to create cache dir {}", cache_dir.display()))?;

    let base_gav_url = format!(
        "{}/{}/{}/{}",
        repo_root_url(&repo),
        group_path,
        artifact,
        version
    );
    let sources_url = format!("{base_gav_url}/{artifact}-{version}-sources.jar");
    let binary_url = format!("{base_gav_url}/{artifact}-{version}.jar");

    let sources_path = cache_dir.join(format!("{artifact}-{version}-sources.jar"));
    let binary_path = cache_dir.join(format!("{artifact}-{version}.jar"));

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        20,
        &format!("Downloading {origin}:{version} archives"),
    )
    .await?;

    let has_sources =
        download_optional_file(&worker.http, &repo, &sources_url, &sources_path).await?;
    let has_binary = download_optional_file(&worker.http, &repo, &binary_url, &binary_path).await?;

    if !has_sources && !has_binary {
        let msg = format!(
            "neither -sources.jar nor .jar found for {origin}:{version} at {base_gav_url}"
        );
        sources::mark_source_failed(&worker.pool, source.id, &msg).await?;
        bail!(msg);
    }

    // Compute combined SHA-256
    let mut hasher = Sha256::new();
    if has_sources {
        let b = tokio::fs::read(&sources_path).await?;
        hasher.update(b"sources:");
        hasher.update(&b);
    }
    if has_binary {
        let b = tokio::fs::read(&binary_path).await?;
        hasher.update(b"binary:");
        hasher.update(&b);
    }
    let combined_sha = hex::encode(hasher.finalize());

    if !req.force
        && let Some(prev) = &existing
        && prev.status == "ready"
        && prev.sha256 == combined_sha
    {
        // Restore ready status and attach to profiles if requested
        let restored = sources::mark_source_ready(
            &worker.pool,
            source.id,
            &combined_sha,
            has_sources.then(|| sources_path.to_string_lossy().into_owned()).as_deref(),
            has_binary.then(|| binary_path.to_string_lossy().into_owned()).as_deref(),
            prev.symbol_count,
        )
        .await?;
        attach_to_profiles(&worker.pool, restored.id, &req.profile_slugs).await?;
        jobs::update_job_progress(
            &worker.pool,
            &worker.bus,
            job_id,
            "succeeded",
            100,
            &format!("Skipped re-indexing {origin}:{version} (SHA-256 unchanged)"),
        )
        .await?;
        return Ok((restored, true));
    }

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        50,
        &format!("Parsing bytecode, AST, hooks, and resources for {origin}:{version}"),
    )
    .await?;

    let sp_opt = has_sources.then(|| sources_path.clone());
    let bp_opt = has_binary.then(|| binary_path.clone());
    let artifact_owned = artifact.to_string();
    let cancel_extract = cancel.clone();

    let extraction = tokio::task::spawn_blocking(move || {
        extract_maven_archives(
            &artifact_owned,
            sp_opt.as_deref(),
            bp_opt.as_deref(),
            &cancel_extract,
        )
    })
    .await
    .context("maven extraction task panicked")??;

    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        85,
        &format!(
            "Persisting {} symbols, {} hooks, {} resources",
            extraction.symbols.len(),
            extraction.hooks.len(),
            extraction.resources.len()
        ),
    )
    .await?;

    let sym_count = sources::replace_source_index(
        &worker.pool,
        source.id,
        &extraction.symbols,
        &extraction.hooks,
        &extraction.resources,
    )
    .await?;

    let ready_source = sources::mark_source_ready(
        &worker.pool,
        source.id,
        &combined_sha,
        has_sources
            .then(|| sources_path.to_string_lossy().into_owned())
            .as_deref(),
        has_binary
            .then(|| binary_path.to_string_lossy().into_owned())
            .as_deref(),
        sym_count,
    )
    .await?;

    attach_to_profiles(&worker.pool, ready_source.id, &req.profile_slugs).await?;

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "succeeded",
        100,
        &format!(
            "Indexed {origin}:{version} ({sym_count} symbols, {} hooks, {} resources)",
            extraction.hooks.len(),
            extraction.resources.len()
        ),
    )
    .await?;

    Ok((ready_source, false))
}

async fn attach_to_profiles(pool: &PgPool, source_id: i32, profile_slugs: &[String]) -> Result<()> {
    for slug in profile_slugs {
        if let Some(p) = profiles::resolve_profile(pool, Some(slug)).await? {
            profiles::attach_source_to_profile(pool, p.profile.id, source_id, PRIORITY_MAVEN)
                .await?;
        }
    }
    Ok(())
}

pub async fn download_optional_file(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    url: &str,
    dest: &Path,
) -> Result<bool> {
    let resp = apply_repo_auth(http.get(url), repo)
        .send()
        .await
        .with_context(|| format!("HTTP error fetching {url}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    if !resp.status().is_success() {
        bail!("unexpected HTTP {} downloading {url}", resp.status());
    }
    let bytes = resp.bytes().await?;
    let tmp = dest.with_extension("jar.part");
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, dest).await?;
    Ok(true)
}

pub struct ArchiveExtraction {
    pub symbols: Vec<ExtractedSymbol>,
    pub hooks: Vec<ExtractedHook>,
    pub resources: Vec<ExtractedResource>,
}

pub fn extract_maven_archives(
    artifact_id: &str,
    sources_jar: Option<&Path>,
    binary_jar: Option<&Path>,
    cancel: &JobCancelToken,
) -> Result<ArchiveExtraction> {
    let mut loader = infer_loader_from_str(artifact_id);
    let mut bytecode_symbols = Vec::new();
    let mut ast_symbols = Vec::new();
    let mut hooks = Vec::new();
    let mut resources = Vec::new();
    let mut seen_meta_paths = std::collections::HashSet::new();

    // 1. Parse compiled .jar for exact JVM bytecode descriptors & metadata
    if let Some(bin_path) = binary_jar {
        let file = std::fs::File::open(bin_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        // First detect loader from metadata files if artifact name didn't specify
        for i in 0..archive.len() {
            if i % 128 == 0 && cancel.is_cancelled() {
                bail!("Stopped by user");
            }
            if let Ok(entry) = archive.by_index(i) {
                let name = entry.name();
                if name == "fabric.mod.json" && loader == "unknown" {
                    loader = "fabric".to_string();
                } else if name == "META-INF/neoforge.mods.toml" && loader == "unknown" {
                    loader = "neoforge".to_string();
                }
            }
        }
        for i in 0..archive.len() {
            if i % 64 == 0 && cancel.is_cancelled() {
                bail!("Stopped by user");
            }
            let Ok(mut entry) = archive.by_index(i) else {
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_string();
            if name.ends_with(".class") && !name.ends_with("module-info.class") {
                let mut bytes = Vec::with_capacity(entry.size() as usize);
                if entry.read_to_end(&mut bytes).is_ok()
                    && let Ok(syms) = parse_class_bytes_to_symbols(&bytes, "")
                {
                    bytecode_symbols.extend(syms);
                }
            } else {
                extract_non_class_entry(
                    &name,
                    &mut entry,
                    &loader,
                    &mut seen_meta_paths,
                    &mut hooks,
                    &mut resources,
                );
            }
        }
    }

    // 2. Parse -sources.jar for Java AST signatures, Javadoc, line numbers, Mixin hooks, and any metadata not in binary jar
    if let Some(src_path) = sources_jar {
        let file = std::fs::File::open(src_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                let name = entry.name();
                if name == "fabric.mod.json" && loader == "unknown" {
                    loader = "fabric".to_string();
                } else if name == "META-INF/neoforge.mods.toml" && loader == "unknown" {
                    loader = "neoforge".to_string();
                }
            }
        }
        for i in 0..archive.len() {
            if i % 64 == 0 && cancel.is_cancelled() {
                bail!("Stopped by user");
            }
            let Ok(mut entry) = archive.by_index(i) else {
                continue;
            };
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_string();
            if name.ends_with(".java") {
                let mut text = String::new();
                if entry.read_to_string(&mut text).is_ok() {
                    if let Ok(parsed) = parse_java_source(&name, &text) {
                        ast_symbols.extend(parsed.symbols);
                    }
                    if let Ok(mixin_hooks) = extract_mixin_hooks_from_java(&name, &text, &loader) {
                        hooks.extend(mixin_hooks);
                    }
                }
            } else {
                extract_non_class_entry(
                    &name,
                    &mut entry,
                    &loader,
                    &mut seen_meta_paths,
                    &mut hooks,
                    &mut resources,
                );
            }
        }
    }

    let symbols = sources::merge_bytecode_and_ast_symbols(bytecode_symbols, ast_symbols);

    Ok(ArchiveExtraction {
        symbols,
        hooks,
        resources,
    })
}

fn extract_non_class_entry<R: Read>(
    name: &str,
    entry: &mut R,
    loader: &str,
    seen: &mut std::collections::HashSet<String>,
    hooks: &mut Vec<ExtractedHook>,
    resources: &mut Vec<ExtractedResource>,
) {
    let is_service = name.starts_with("META-INF/services/") && !name.ends_with('/');
    let is_fabric_meta = name == "fabric.mod.json";
    let is_neo_meta = name == "META-INF/neoforge.mods.toml";
    let is_aw = name.ends_with(".accesswidener");
    let is_at = name.ends_with("accesstransformer.cfg");
    let is_mixin_json = name.ends_with(".mixins.json");
    let is_resource = name.starts_with("assets/") || name.starts_with("data/");

    if !(is_service
        || is_fabric_meta
        || is_neo_meta
        || is_aw
        || is_at
        || is_mixin_json
        || is_resource)
    {
        return;
    }

    if !seen.insert(name.to_string()) {
        return;
    }

    if is_resource {
        let text = if name.ends_with(".json") {
            let mut s = String::new();
            entry.read_to_string(&mut s).ok().map(|_| s)
        } else {
            None
        };
        if let Some(res) = extract_resource_from_file(name, text.as_deref()) {
            resources.push(res);
        }
        return;
    }

    let mut content = String::new();
    if entry.read_to_string(&mut content).is_err() {
        return;
    }

    if is_service {
        hooks.extend(parse_service_loader_file(name, &content, loader));
    } else if is_fabric_meta {
        if let Ok((_, h)) = parse_fabric_mod_json(name, &content) {
            hooks.extend(h);
        }
    } else if is_neo_meta {
        if let Ok((_, h)) = parse_neoforge_mods_toml(name, &content) {
            hooks.extend(h);
        }
    } else if is_aw {
        hooks.extend(parse_access_widener(name, &content, "fabric"));
    } else if is_at {
        hooks.extend(parse_access_transformer(name, &content, "neoforge"));
    } else if is_mixin_json {
        hooks.extend(parse_mixin_config_json(name, &content, loader));
    }
}

use sqlx::PgPool;

#[allow(dead_code)]
fn _path_check(_: &PathBuf) {}
