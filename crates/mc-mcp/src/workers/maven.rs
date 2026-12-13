use crate::db::{jobs, profiles, sources};
use crate::workers::{JobCancelToken, MAX_NESTED_JAR_DEPTH, WorkerPool, is_nested_jar_entry};
use anyhow::{Context, Result, anyhow, bail};
use futures::stream::{self, StreamExt};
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
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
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

pub fn encode_url_path_segments(path: &str) -> String {
    path.trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|seg| urlencoding::encode(seg).into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Browse a Maven repository directory tree.
/// - For `reposilite` repos, queries `GET {base_url}/api/maven/details/{repository_path}/{path}`
///   (with automatic fallback to HTML directory index parsing).
/// - For `standard` repos (Fabric, NeoForge, Apache/Nginx/etc.), fetches the HTML directory
///   listing at `{repo_root}/{path}/` and parses `<a href="...">` entries.
pub async fn browse_repository(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    subpath: &str,
) -> Result<MavenBrowseResult> {
    let clean_sub = subpath.trim_matches('/');

    if repo.repo_type == "reposilite" {
        match browse_reposilite(http, repo, clean_sub).await {
            Ok(res) => return Ok(res),
            Err(reposilite_err) => {
                // Fall back to standard HTML directory listing if Reposilite API is unavailable
                if let Ok(html_res) = browse_html_directory(http, repo, clean_sub).await {
                    return Ok(html_res);
                }
                return Err(reposilite_err);
            }
        }
    }

    browse_html_directory(http, repo, clean_sub).await
}

async fn browse_reposilite(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    clean_sub: &str,
) -> Result<MavenBrowseResult> {
    let repo_seg = repo.repository_path.trim_matches('/');
    let mut url = format!("{}/api/maven/details", repo.base_url.trim_end_matches('/'));
    if !repo_seg.is_empty() {
        url.push('/');
        url.push_str(&encode_url_path_segments(repo_seg));
    }
    if !clean_sub.is_empty() {
        url.push('/');
        url.push_str(&encode_url_path_segments(clean_sub));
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

    let mut entries: Vec<MavenBrowseEntry> = details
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

    order_directories_first(&mut entries);

    Ok(MavenBrowseResult {
        repository: repo.name.clone(),
        path: clean_sub.to_string(),
        entries,
    })
}

async fn browse_html_directory(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    clean_sub: &str,
) -> Result<MavenBrowseResult> {
    let root = repo_root_url(repo);
    let url = if clean_sub.is_empty() {
        format!("{root}/")
    } else {
        format!("{root}/{}/", encode_url_path_segments(clean_sub))
    };

    let resp = apply_repo_auth(http.get(&url), repo)
        .send()
        .await
        .with_context(|| format!("failed to fetch directory index at {url}"))?;

    if !resp.status().is_success() {
        bail!(
            "repository browse returned HTTP {} for {}",
            resp.status(),
            url
        );
    }

    let html = resp
        .text()
        .await
        .with_context(|| format!("failed to read HTML directory index from {url}"))?;

    let entries = parse_html_directory_index(&html, repo.repository_path.trim_matches('/'), clean_sub);

    Ok(MavenBrowseResult {
        repository: repo.name.clone(),
        path: clean_sub.to_string(),
        entries,
    })
}

fn order_directories_first(entries: &mut Vec<MavenBrowseEntry>) {
    let mut dirs = Vec::with_capacity(entries.len());
    let mut files = Vec::new();
    for entry in entries.drain(..) {
        if entry.entry_type == "directory" {
            dirs.push(entry);
        } else {
            files.push(entry);
        }
    }
    dirs.extend(files);
    *entries = dirs;
}

pub fn parse_html_directory_index(
    html: &str,
    repo_seg: &str,
    clean_sub: &str,
) -> Vec<MavenBrowseEntry> {
    static ANCHOR_RE: OnceLock<Regex> = OnceLock::new();
    let re = ANCHOR_RE.get_or_init(|| {
        Regex::new(r#"(?i)<a\s+[^>]*href\s*=\s*(?:"([^"]+)"|'([^']+)')[^>]*>([^<]*)</a>([^\r\n<]*)"#)
            .expect("valid anchor regex")
    });

    // Expected absolute path prefix (without leading slash) for servers that emit root-relative links
    let mut prefix_parts = Vec::new();
    if !repo_seg.is_empty() {
        prefix_parts.push(repo_seg.trim_matches('/'));
    }
    if !clean_sub.is_empty() {
        prefix_parts.push(clean_sub.trim_matches('/'));
    }
    let expected_abs_prefix = if prefix_parts.is_empty() {
        String::new()
    } else {
        format!("{}/", prefix_parts.join("/"))
    };

    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    for cap in re.captures_iter(html) {
        let raw_href = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|m| m.as_str().trim())
            .unwrap_or("");
        let link_text = cap.get(3).map(|m| m.as_str().trim()).unwrap_or("");
        let trailing = cap.get(4).map(|m| m.as_str()).unwrap_or("");

        if raw_href.is_empty()
            || raw_href.starts_with('#')
            || raw_href.starts_with('?')
            || raw_href.contains("://")
            || raw_href.starts_with("mailto:")
            || raw_href.starts_with("javascript:")
        {
            continue;
        }
        if link_text == "../"
            || link_text == ".."
            || link_text.eq_ignore_ascii_case("parent directory")
        {
            continue;
        }

        // Strip query/fragment
        let mut href = raw_href.split(['?', '#']).next().unwrap_or("");
        // Strip leading `./`
        while let Some(stripped) = href.strip_prefix("./") {
            href = stripped;
        }

        // Handle root-relative paths like `/releases/com/` or `/`
        if let Some(after_slash) = href.strip_prefix('/') {
            if after_slash.is_empty() {
                continue;
            }
            let decoded_abs = urlencoding::decode(after_slash)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| after_slash.to_string());
            if expected_abs_prefix.is_empty() {
                // Only accept direct children at root
                let is_dir = decoded_abs.ends_with('/');
                let name = decoded_abs.trim_end_matches('/');
                if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                    continue;
                }
                if !seen.insert(name.to_string()) {
                    continue;
                }
                let content_length = if is_dir {
                    None
                } else {
                    parse_trailing_size(trailing)
                };
                entries.push(MavenBrowseEntry {
                    name: name.to_string(),
                    entry_type: if is_dir { "directory" } else { "file" }.to_string(),
                    path: name.to_string(),
                    content_length,
                });
                continue;
            } else if let Some(rel) = decoded_abs.strip_prefix(&expected_abs_prefix) {
                let is_dir = rel.ends_with('/');
                let name = rel.trim_end_matches('/');
                if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                    continue;
                }
                if !seen.insert(name.to_string()) {
                    continue;
                }
                let full_path = if clean_sub.is_empty() {
                    name.to_string()
                } else {
                    format!("{clean_sub}/{name}")
                };
                let content_length = if is_dir {
                    None
                } else {
                    parse_trailing_size(trailing)
                };
                entries.push(MavenBrowseEntry {
                    name: name.to_string(),
                    entry_type: if is_dir { "directory" } else { "file" }.to_string(),
                    path: full_path,
                    content_length,
                });
                continue;
            } else {
                // Parent or unrelated site link
                continue;
            }
        }

        let is_dir = href.ends_with('/');
        let trimmed = href.trim_end_matches('/');
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains('/') {
            continue;
        }

        let decoded = urlencoding::decode(trimmed)
            .map(|c| c.into_owned())
            .unwrap_or_else(|_| trimmed.to_string());
        if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains('/') {
            continue;
        }
        if !seen.insert(decoded.clone()) {
            continue;
        }

        let full_path = if clean_sub.is_empty() {
            decoded.clone()
        } else {
            format!("{clean_sub}/{decoded}")
        };
        let content_length = if is_dir {
            None
        } else {
            parse_trailing_size(trailing)
        };

        entries.push(MavenBrowseEntry {
            name: decoded,
            entry_type: if is_dir { "directory" } else { "file" }.to_string(),
            path: full_path,
            content_length,
        });
    }

    order_directories_first(&mut entries);
    entries
}

fn parse_trailing_size(trailing: &str) -> Option<u64> {
    let tok = trailing.split_whitespace().last()?;
    if tok == "-" {
        return None;
    }
    if let Ok(bytes) = tok.parse::<u64>() {
        return Some(bytes);
    }
    let upper = tok.to_ascii_uppercase();
    let (num_str, mult) = if let Some(s) = upper.strip_suffix("GB").or_else(|| upper.strip_suffix('G')) {
        (s, 1024.0 * 1024.0 * 1024.0)
    } else if let Some(s) = upper.strip_suffix("MB").or_else(|| upper.strip_suffix('M')) {
        (s, 1024.0 * 1024.0)
    } else if let Some(s) = upper.strip_suffix("KB").or_else(|| upper.strip_suffix('K')) {
        (s, 1024.0)
    } else {
        return None;
    };
    let val = num_str.parse::<f64>().ok()?;
    if val.is_finite() && val >= 0.0 {
        Some((val * mult).round() as u64)
    } else {
        None
    }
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
        encode_url_path_segments(&group_path),
        urlencoding::encode(artifact),
        urlencoding::encode(&version)
    );
    let sources_filename = format!("{artifact}-{version}-sources.jar");
    let binary_filename = format!("{artifact}-{version}.jar");
    let sources_url = format!("{base_gav_url}/{}", urlencoding::encode(&sources_filename));
    let binary_url = format!("{base_gav_url}/{}", urlencoding::encode(&binary_filename));

    let sources_path = cache_dir.join(&sources_filename);
    let binary_path = cache_dir.join(&binary_filename);
    let sources_tmp = cache_dir.join(format!("{sources_filename}.dl"));
    let binary_tmp = cache_dir.join(format!("{binary_filename}.dl"));

    jobs::update_job_progress(
        &worker.pool,
        &worker.bus,
        job_id,
        "running",
        20,
        &format!("Downloading {origin}:{version} archives"),
    )
    .await?;

    let mut has_sources =
        download_optional_file(&worker.http, &repo, &sources_url, &sources_tmp).await?;
    let has_binary = download_optional_file(&worker.http, &repo, &binary_url, &binary_tmp).await?;

    if !has_sources && !has_binary {
        let msg = format!(
            "neither -sources.jar nor .jar found for {origin}:{version} at {base_gav_url}"
        );
        sources::mark_source_failed(&worker.pool, source.id, &msg).await?;
        bail!(msg);
    }

    // Compute combined SHA-256 over the raw downloaded outer archives (with jij-v2 tag so
    // pre-JiJ indexed artifacts re-index cleanly once).
    let mut hasher = Sha256::new();
    hasher.update(b"jij-v2:");
    if has_sources {
        let b = tokio::fs::read(&sources_tmp).await?;
        hasher.update(b"sources:");
        hasher.update(&b);
    }
    if has_binary {
        let b = tokio::fs::read(&binary_tmp).await?;
        hasher.update(b"binary:");
        hasher.update(&b);
    }
    let combined_sha = hex::encode(hasher.finalize());

    if !req.force
        && let Some(prev) = &existing
        && prev.status == "ready"
        && prev.sha256 == combined_sha
    {
        // Keep previously cached (and possibly JiJ-enriched) JARs untouched on disk
        let _ = tokio::fs::remove_file(&sources_tmp).await;
        let _ = tokio::fs::remove_file(&binary_tmp).await;
        let restored = sources::mark_source_ready(
            &worker.pool,
            source.id,
            &combined_sha,
            prev.sources_jar_path
                .as_deref()
                .or_else(|| has_sources.then(|| sources_path.to_str()).flatten()),
            prev.binary_jar_path
                .as_deref()
                .or_else(|| has_binary.then(|| binary_path.to_str()).flatten()),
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

    if has_sources {
        tokio::fs::rename(&sources_tmp, &sources_path).await?;
    } else {
        let _ = tokio::fs::remove_file(&sources_tmp).await;
    }
    if has_binary {
        tokio::fs::rename(&binary_tmp, &binary_path).await?;
    } else {
        let _ = tokio::fs::remove_file(&binary_tmp).await;
    }

    // If the binary JAR bundles nested Jar-in-Jar modules (e.g. Fabric API's META-INF/jars/*.jar),
    // fetch matching module `-sources.jar` files via the POM and bundle them into `sources_path`.
    if has_binary {
        let enriched = enrich_jij_sources_jar(
            &worker.http,
            &repo,
            req.group_id.trim(),
            artifact,
            &version,
            &binary_path,
            &sources_path,
            has_sources,
            cancel,
        )
        .await?;
        if enriched.bundled_count > 0 {
            has_sources = true;
            jobs::update_job_progress(
                &worker.pool,
                &worker.bus,
                job_id,
                "running",
                40,
                &format!(
                    "Bundled {} nested Jar-in-Jar source archives for {origin}:{version}",
                    enriched.bundled_count
                ),
            )
            .await?;
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PomDependency {
    pub group_id: String,
    pub artifact_id: String,
    pub version: String,
}

#[derive(Debug, Clone, Default)]
pub struct JijSourcesEnrichment {
    pub nested_jars_found: usize,
    pub bundled_count: usize,
}

/// Parse `<dependencies><dependency>` entries from a Maven `.pom` XML document.
/// Skips `test`-scoped dependencies and unresolved `${...}` placeholders.
pub fn parse_pom_dependencies(xml: &str) -> Vec<PomDependency> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut path_stack: Vec<String> = Vec::new();
    let mut in_dep = false;
    let mut group_id = String::new();
    let mut artifact_id = String::new();
    let mut version = String::new();
    let mut scope = String::new();
    let mut out = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).to_string();
                let local = tag.rsplit(':').next().unwrap_or(&tag).to_string();
                // Only inspect top-level <project><dependencies><dependency>, not <dependencyManagement>
                if local == "dependency"
                    && path_stack.len() >= 2
                    && path_stack[path_stack.len() - 1] == "dependencies"
                    && path_stack[path_stack.len() - 2] == "project"
                {
                    in_dep = true;
                    group_id.clear();
                    artifact_id.clear();
                    version.clear();
                    scope.clear();
                }
                path_stack.push(local);
            }
            Ok(Event::Text(t)) if in_dep => {
                let text = t.unescape().unwrap_or_default().trim().to_string();
                if text.is_empty() {
                    buf.clear();
                    continue;
                }
                match path_stack.last().map(String::as_str) {
                    Some("groupId") => group_id = text,
                    Some("artifactId") => artifact_id = text,
                    Some("version") => version = text,
                    Some("scope") => scope = text,
                    _ => {}
                }
            }
            Ok(Event::End(_)) => {
                let popped = path_stack.pop();
                if popped.as_deref() == Some("dependency") && in_dep {
                    in_dep = false;
                    let is_test = scope.eq_ignore_ascii_case("test");
                    if !is_test
                        && !group_id.is_empty()
                        && !artifact_id.is_empty()
                        && !version.is_empty()
                        && !group_id.contains("${")
                        && !artifact_id.contains("${")
                        && !version.contains("${")
                    {
                        out.push(PomDependency {
                            group_id: group_id.clone(),
                            artifact_id: artifact_id.clone(),
                            version: version.clone(),
                        });
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    out
}

fn list_nested_jar_filenames(jar_path: &Path) -> Result<Vec<String>> {
    let file = std::fs::File::open(jar_path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut names = Vec::new();
    for i in 0..archive.len() {
        if let Ok(entry) = archive.by_index(i) {
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().trim_start_matches('/');
            if is_nested_jar_entry(name) {
                if let Some(fname) = name.rsplit('/').next() {
                    names.push(fname.to_string());
                }
            }
        }
    }
    Ok(names)
}

fn archive_has_nested_jars(jar_path: &Path) -> bool {
    list_nested_jar_filenames(jar_path)
        .map(|v| !v.is_empty())
        .unwrap_or(false)
}

/// For Jar-in-Jar Maven artifacts (like `net.fabricmc.fabric-api:fabric-api`, whose binary JAR
/// bundles 55+ modules in `META-INF/jars/*.jar` while its outer `-sources.jar` has no Java files),
/// fetches the matching module `-sources.jar` files from the same Maven repository via the `.pom`
/// and embeds them under `META-INF/jars/<module>-sources.jar` inside `sources_path`.
#[allow(clippy::too_many_arguments)]
pub async fn enrich_jij_sources_jar(
    http: &reqwest::Client,
    repo: &RepositoryRecord,
    group_id: &str,
    artifact_id: &str,
    version: &str,
    binary_jar: &Path,
    sources_path: &Path,
    has_outer_sources: bool,
    cancel: &JobCancelToken,
) -> Result<JijSourcesEnrichment> {
    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    let bin_owned = binary_jar.to_path_buf();
    let nested_names = tokio::task::spawn_blocking(move || list_nested_jar_filenames(&bin_owned))
        .await
        .context("nested jar scan panicked")??;

    if nested_names.is_empty() {
        return Ok(JijSourcesEnrichment::default());
    }

    if has_outer_sources {
        let src_check = sources_path.to_path_buf();
        let already_nested =
            tokio::task::spawn_blocking(move || archive_has_nested_jars(&src_check))
                .await
                .unwrap_or(false);
        if already_nested {
            return Ok(JijSourcesEnrichment {
                nested_jars_found: nested_names.len(),
                bundled_count: 0,
            });
        }
    }

    // Fetch POM to map nested JAR filenames -> Maven GAV coordinates
    let group_path = group_id.replace('.', "/");
    let pom_filename = format!("{artifact_id}-{version}.pom");
    let pom_url = format!(
        "{}/{}/{}/{}/{}",
        repo_root_url(repo),
        encode_url_path_segments(&group_path),
        urlencoding::encode(artifact_id),
        urlencoding::encode(version),
        urlencoding::encode(&pom_filename)
    );

    let pom_xml = match apply_repo_auth(http.get(&pom_url), repo).send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(txt) => txt,
            Err(_) => {
                return Ok(JijSourcesEnrichment {
                    nested_jars_found: nested_names.len(),
                    bundled_count: 0,
                });
            }
        },
        _ => {
            return Ok(JijSourcesEnrichment {
                nested_jars_found: nested_names.len(),
                bundled_count: 0,
            });
        }
    };

    let deps = parse_pom_dependencies(&pom_xml);
    let nested_set: HashSet<String> = nested_names.iter().cloned().collect();

    let mut matched_deps = Vec::new();
    let mut seen_dep_keys = HashSet::new();
    for dep in deps {
        let expected_jar = format!("{}-{}.jar", dep.artifact_id, dep.version);
        let prefix = format!("{}-{}", dep.artifact_id, dep.version);
        let matches = nested_set.contains(&expected_jar)
            || nested_names
                .iter()
                .any(|n| n.starts_with(&prefix) && n.ends_with(".jar"));
        if matches && seen_dep_keys.insert((dep.group_id.clone(), dep.artifact_id.clone(), dep.version.clone())) {
            matched_deps.push(dep);
        }
    }

    if matched_deps.is_empty() {
        return Ok(JijSourcesEnrichment {
            nested_jars_found: nested_names.len(),
            bundled_count: 0,
        });
    }

    // Download matching module `-sources.jar` files concurrently (bounded to 8 in-flight)
    let root = repo_root_url(repo);
    let downloaded: Vec<(String, Vec<u8>)> = stream::iter(matched_deps.into_iter())
        .map(|dep| {
            let http = http.clone();
            let repo = repo.clone();
            let root = root.clone();
            let cancel = cancel.clone();
            async move {
                if cancel.is_cancelled() {
                    return None;
                }
                let dep_group_path = dep.group_id.replace('.', "/");
                let filename = format!("{}-{}-sources.jar", dep.artifact_id, dep.version);
                let url = format!(
                    "{}/{}/{}/{}/{}",
                    root,
                    encode_url_path_segments(&dep_group_path),
                    urlencoding::encode(&dep.artifact_id),
                    urlencoding::encode(&dep.version),
                    urlencoding::encode(&filename)
                );
                let resp = apply_repo_auth(http.get(&url), &repo).send().await.ok()?;
                if !resp.status().is_success() {
                    return None;
                }
                let bytes = resp.bytes().await.ok()?.to_vec();
                if bytes.is_empty() {
                    return None;
                }
                Some((filename, bytes))
            }
        })
        .buffer_unordered(8)
        .filter_map(|item| async move { item })
        .collect()
        .await;

    if cancel.is_cancelled() {
        bail!("Stopped by user");
    }

    if downloaded.is_empty() {
        return Ok(JijSourcesEnrichment {
            nested_jars_found: nested_names.len(),
            bundled_count: 0,
        });
    }

    let bundled_count = downloaded.len();
    let sources_dest = sources_path.to_path_buf();
    let had_outer = has_outer_sources;
    tokio::task::spawn_blocking(move || -> Result<()> {
        let part_path = sources_dest.with_extension("jar.jij.part");
        {
            let out_file = std::fs::File::create(&part_path)?;
            let mut writer = zip::ZipWriter::new(out_file);
            let mut written_names = HashSet::new();

            if had_outer && sources_dest.is_file() {
                if let Ok(existing_file) = std::fs::File::open(&sources_dest)
                    && let Ok(mut existing_archive) = zip::ZipArchive::new(existing_file)
                {
                    for i in 0..existing_archive.len() {
                        if let Ok(mut entry) = existing_archive.by_index(i) {
                            let name = entry.name().to_string();
                            if entry.is_dir() || !written_names.insert(name.clone()) {
                                continue;
                            }
                            let mut buf = Vec::with_capacity(entry.size() as usize);
                            if entry.read_to_end(&mut buf).is_ok() {
                                let opts = zip::write::SimpleFileOptions::default()
                                    .compression_method(zip::CompressionMethod::Deflated);
                                writer.start_file(&name, opts)?;
                                writer.write_all(&buf)?;
                            }
                        }
                    }
                }
            }

            let stored_opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (filename, bytes) in downloaded {
                let entry_name = format!("META-INF/jars/{filename}");
                if !written_names.insert(entry_name.clone()) {
                    continue;
                }
                // Verify it's a valid ZIP before embedding
                if zip::ZipArchive::new(Cursor::new(&bytes)).is_err() {
                    continue;
                }
                writer.start_file(&entry_name, stored_opts)?;
                writer.write_all(&bytes)?;
            }

            writer.finish()?;
        }
        std::fs::rename(&part_path, &sources_dest)?;
        Ok(())
    })
    .await
    .context("failed to bundle JiJ sources JAR")??;

    Ok(JijSourcesEnrichment {
        nested_jars_found: nested_names.len(),
        bundled_count,
    })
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
    let mut seen_meta_paths = HashSet::new();

    // 1. Parse compiled .jar (including nested META-INF/jars/*.jar & META-INF/jarjar/*.jar)
    //    for exact JVM bytecode descriptors & metadata
    if let Some(bin_path) = binary_jar {
        let file = std::fs::File::open(bin_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        extract_binary_archive(
            &mut archive,
            "",
            0,
            &mut loader,
            &mut seen_meta_paths,
            &mut bytecode_symbols,
            &mut hooks,
            &mut resources,
            cancel,
        )?;
    }

    // 2. Parse -sources.jar (including nested META-INF/jars/*.jar & META-INF/jarjar/*.jar)
    //    for Java AST signatures, Javadoc, line numbers, Mixin hooks, and metadata
    if let Some(src_path) = sources_jar {
        let file = std::fs::File::open(src_path)?;
        let mut archive = zip::ZipArchive::new(file)?;
        extract_sources_archive(
            &mut archive,
            "",
            0,
            &mut loader,
            &mut seen_meta_paths,
            &mut ast_symbols,
            &mut hooks,
            &mut resources,
            cancel,
        )?;
    }

    let symbols = sources::merge_bytecode_and_ast_symbols(bytecode_symbols, ast_symbols);

    Ok(ArchiveExtraction {
        symbols,
        hooks,
        resources,
    })
}

#[allow(clippy::too_many_arguments)]
fn extract_binary_archive<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    jar_prefix: &str,
    depth: usize,
    loader: &mut String,
    seen_meta_paths: &mut HashSet<String>,
    bytecode_symbols: &mut Vec<ExtractedSymbol>,
    hooks: &mut Vec<ExtractedHook>,
    resources: &mut Vec<ExtractedResource>,
    cancel: &JobCancelToken,
) -> Result<()> {
    // First detect loader from metadata files if artifact name didn't specify
    for i in 0..archive.len() {
        if i % 128 == 0 && cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().trim_start_matches('/');
            if name == "fabric.mod.json" && *loader == "unknown" {
                *loader = "fabric".to_string();
            } else if name == "META-INF/neoforge.mods.toml" && *loader == "unknown" {
                *loader = "neoforge".to_string();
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
        let name = entry.name().trim_start_matches('/').to_string();
        if is_nested_jar_entry(&name) && depth < MAX_NESTED_JAR_DEPTH {
            let mut nested_bytes = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut nested_bytes).is_ok()
                && let Ok(mut nested_archive) = zip::ZipArchive::new(Cursor::new(nested_bytes))
            {
                let nested_prefix = format!("{jar_prefix}{name}!/");
                extract_binary_archive(
                    &mut nested_archive,
                    &nested_prefix,
                    depth + 1,
                    loader,
                    seen_meta_paths,
                    bytecode_symbols,
                    hooks,
                    resources,
                    cancel,
                )?;
            }
        } else if name.ends_with(".class") && !name.ends_with("module-info.class") {
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut bytes).is_ok()
                && let Ok(mut syms) = parse_class_bytes_to_symbols(&bytes, "")
            {
                if !jar_prefix.is_empty() {
                    for s in &mut syms {
                        s.file_path = format!("{jar_prefix}{}", s.file_path);
                    }
                }
                bytecode_symbols.extend(syms);
            }
        } else {
            extract_non_class_entry(
                &name,
                jar_prefix,
                &mut entry,
                loader,
                seen_meta_paths,
                hooks,
                resources,
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn extract_sources_archive<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    jar_prefix: &str,
    depth: usize,
    loader: &mut String,
    seen_meta_paths: &mut HashSet<String>,
    ast_symbols: &mut Vec<ExtractedSymbol>,
    hooks: &mut Vec<ExtractedHook>,
    resources: &mut Vec<ExtractedResource>,
    cancel: &JobCancelToken,
) -> Result<()> {
    for i in 0..archive.len() {
        if i % 128 == 0 && cancel.is_cancelled() {
            bail!("Stopped by user");
        }
        if let Ok(entry) = archive.by_index(i) {
            let name = entry.name().trim_start_matches('/');
            if name == "fabric.mod.json" && *loader == "unknown" {
                *loader = "fabric".to_string();
            } else if name == "META-INF/neoforge.mods.toml" && *loader == "unknown" {
                *loader = "neoforge".to_string();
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
        let name = entry.name().trim_start_matches('/').to_string();
        if is_nested_jar_entry(&name) && depth < MAX_NESTED_JAR_DEPTH {
            let mut nested_bytes = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut nested_bytes).is_ok()
                && let Ok(mut nested_archive) = zip::ZipArchive::new(Cursor::new(nested_bytes))
            {
                let nested_prefix = format!("{jar_prefix}{name}!/");
                extract_sources_archive(
                    &mut nested_archive,
                    &nested_prefix,
                    depth + 1,
                    loader,
                    seen_meta_paths,
                    ast_symbols,
                    hooks,
                    resources,
                    cancel,
                )?;
            }
        } else if name.ends_with(".java") {
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok() {
                let display_path = if jar_prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{jar_prefix}{name}")
                };
                if let Ok(parsed) = parse_java_source(&display_path, &text) {
                    ast_symbols.extend(parsed.symbols);
                }
                if let Ok(mixin_hooks) = extract_mixin_hooks_from_java(&display_path, &text, loader)
                {
                    hooks.extend(mixin_hooks);
                }
            }
        } else {
            extract_non_class_entry(
                &name,
                jar_prefix,
                &mut entry,
                loader,
                seen_meta_paths,
                hooks,
                resources,
            );
        }
    }
    Ok(())
}

fn extract_non_class_entry<R: Read>(
    name: &str,
    jar_prefix: &str,
    entry: &mut R,
    loader: &str,
    seen: &mut HashSet<String>,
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

    // Deduplicate across binary + sources archives (including matching nested `-sources.jar` pairs)
    // while keeping distinct nested JARs separate so every nested module's fabric.mod.json is indexed.
    let dedup_prefix = jar_prefix.replace("-sources.jar!/", ".jar!/");
    let dedup_key = format!("{dedup_prefix}{name}");
    if !seen.insert(dedup_key) {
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

    let display_path = if jar_prefix.is_empty() {
        name.to_string()
    } else {
        format!("{jar_prefix}{name}")
    };

    if is_service {
        hooks.extend(parse_service_loader_file(&display_path, &content, loader));
    } else if is_fabric_meta {
        if let Ok((_, h)) = parse_fabric_mod_json(&display_path, &content) {
            hooks.extend(h);
        }
    } else if is_neo_meta {
        if let Ok((_, h)) = parse_neoforge_mods_toml(&display_path, &content) {
            hooks.extend(h);
        }
    } else if is_aw {
        hooks.extend(parse_access_widener(&display_path, &content, "fabric"));
    } else if is_at {
        hooks.extend(parse_access_transformer(&display_path, &content, "neoforge"));
    } else if is_mixin_json {
        hooks.extend(parse_mixin_config_json(&display_path, &content, loader));
    }
}

use sqlx::PgPool;

#[allow(dead_code)]
fn _path_check(_: &PathBuf) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workers::{read_zip_entry_bytes, read_zip_entry_string};

    #[test]
    fn parses_fabric_nginx_html_directory_index() {
        let html = r#"<html>
<head><title>Index of /net/fabricmc/fabric-api/fabric-api/0.119.2+1.21.4/</title></head>
<body>
<h1>Index of /net/fabricmc/fabric-api/fabric-api/0.119.2+1.21.4/</h1><hr><pre><a href="../">../</a>
<a href="0.155.4%2B26.1.2/">0.155.4+26.1.2/</a>                                    04-Dec-2026 14:46       -
<a href="fabric-api-0.119.2%2B1.21.4-sources.jar">fabric-api-0.119.2+1.21.4-sources.jar</a>              19-Mar-2025 10:29    6043
<a href="fabric-api-0.119.2%2B1.21.4.jar">fabric-api-0.119.2+1.21.4.jar</a>                      19-Mar-2025 10:29      2M
<a href="fabric-api-0.119.2%2B1.21.4-fatjavadoc.jar.asc.sha256">fabric-api-0.119.2+1.21.4-fatjavadoc.jar.asc.sh..&gt;</a> 19-Mar-2025 10:30      64
</pre><hr></body>
</html>"#;

        let entries = parse_html_directory_index(html, "", "net/fabricmc/fabric-api/fabric-api");
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].name, "0.155.4+26.1.2");
        assert_eq!(entries[0].entry_type, "directory");
        assert_eq!(
            entries[0].path,
            "net/fabricmc/fabric-api/fabric-api/0.155.4+26.1.2"
        );
        assert_eq!(entries[0].content_length, None);

        assert_eq!(entries[1].name, "fabric-api-0.119.2+1.21.4-sources.jar");
        assert_eq!(entries[1].entry_type, "file");
        assert_eq!(entries[1].content_length, Some(6043));

        assert_eq!(entries[2].name, "fabric-api-0.119.2+1.21.4.jar");
        assert_eq!(entries[2].content_length, Some(2 * 1024 * 1024));

        // Must preserve full filename from href rather than Nginx truncated link text
        assert_eq!(
            entries[3].name,
            "fabric-api-0.119.2+1.21.4-fatjavadoc.jar.asc.sha256"
        );
        assert_eq!(entries[3].content_length, Some(64));
    }

    #[test]
    fn parses_neoforge_html_directory_index() {
        let html = r#"<!DOCTYPE html>
<html lang='en'>
    <body>
        <h1>Index of /releases/</h1>
        <ul>
            <li class='back'>
                <a href='/'>Parent Directory</a>
            </li>
            <li class="file"><a href="./maven-metadata.xml">maven-metadata.xml</a></li>
            <li class="directory"><a href="./net/">net/</a></li>
            <li class="directory"><a href="./org/">org/</a></li>
        </ul>
    </body>
</html>"#;

        let entries = parse_html_directory_index(html, "releases", "");
        assert_eq!(entries.len(), 3);
        // Directories ordered first
        assert_eq!(entries[0].name, "net");
        assert_eq!(entries[0].entry_type, "directory");
        assert_eq!(entries[1].name, "org");
        assert_eq!(entries[1].entry_type, "directory");
        assert_eq!(entries[2].name, "maven-metadata.xml");
        assert_eq!(entries[2].entry_type, "file");
    }

    #[test]
    fn parses_pom_dependencies_and_skips_test_and_dep_mgmt() {
        let pom = r#"<?xml version="1.0" encoding="UTF-8"?>
<project>
  <dependencyManagement>
    <dependencies>
      <dependency>
        <groupId>net.fabricmc</groupId>
        <artifactId>ignored-managed</artifactId>
        <version>1.0.0</version>
      </dependency>
    </dependencies>
  </dependencyManagement>
  <dependencies>
    <dependency>
      <groupId>net.fabricmc.fabric-api</groupId>
      <artifactId>fabric-api-base</artifactId>
      <version>2.0.3+ece063234c</version>
      <scope>compile</scope>
    </dependency>
    <dependency>
      <groupId>org.junit.jupiter</groupId>
      <artifactId>junit-jupiter</artifactId>
      <version>5.10.0</version>
      <scope>test</scope>
    </dependency>
    <dependency>
      <groupId>com.example</groupId>
      <artifactId>placeholder</artifactId>
      <version>${project.version}</version>
    </dependency>
  </dependencies>
</project>"#;

        let deps = parse_pom_dependencies(pom);
        assert_eq!(
            deps,
            vec![PomDependency {
                group_id: "net.fabricmc.fabric-api".into(),
                artifact_id: "fabric-api-base".into(),
                version: "2.0.3+ece063234c".into(),
            }]
        );
    }

    fn make_zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, data) in entries {
                w.start_file(*name, opts).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn extracts_and_reads_nested_jar_in_jar_archives() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_path = tmp.path().join("fabric-api-0.155.4+26.1.2.jar");
        let src_path = tmp.path().join("fabric-api-0.155.4+26.1.2-sources.jar");

        let sub_a_fabric_json = br#"{
            "schemaVersion": 1,
            "id": "fabric-api-base",
            "version": "2.0.3",
            "entrypoints": { "main": ["net.fabricmc.fabric.impl.base.BaseInit"] }
        }"#;
        let sub_b_fabric_json = br#"{
            "schemaVersion": 1,
            "id": "fabric-events-v1",
            "version": "5.0.0",
            "entrypoints": { "main": ["net.fabricmc.fabric.impl.events.EventsInit"] }
        }"#;
        let sub_a_java = br#"package net.fabricmc.fabric.api.event;
/**
 * Fabric base event contract.
 */
public interface Event<T> {
    T invoker();
}
"#;

        let nested_a_bin = make_zip_bytes(&[
            ("fabric.mod.json", sub_a_fabric_json),
            ("assets/fabric-api-base/lang/en_us.json", br#"{"key.a":"A"}"#),
        ]);
        let nested_b_bin = make_zip_bytes(&[
            ("fabric.mod.json", sub_b_fabric_json),
        ]);
        let outer_bin = make_zip_bytes(&[
            ("fabric.mod.json", br#"{"schemaVersion":1,"id":"fabric-api","version":"0.155.4"}"#),
            ("META-INF/jars/fabric-api-base-2.0.3.jar", &nested_a_bin),
            ("META-INF/jarjar/fabric-events-v1-5.0.0.jar", &nested_b_bin),
        ]);
        std::fs::write(&bin_path, outer_bin).unwrap();

        let nested_a_src = make_zip_bytes(&[
            ("fabric.mod.json", sub_a_fabric_json),
            ("net/fabricmc/fabric/api/event/Event.java", sub_a_java),
        ]);
        let outer_src = make_zip_bytes(&[
            ("fabric.mod.json", br#"{"schemaVersion":1,"id":"fabric-api","version":"0.155.4"}"#),
            ("META-INF/jars/fabric-api-base-2.0.3-sources.jar", &nested_a_src),
        ]);
        std::fs::write(&src_path, outer_src).unwrap();

        let extraction = extract_maven_archives(
            "fabric-api",
            Some(&src_path),
            Some(&bin_path),
            &JobCancelToken::new(),
        )
        .unwrap();

        // Java AST from nested `-sources.jar` must be indexed with nested `jar!/path` file_path
        let event_sym = extraction
            .symbols
            .iter()
            .find(|s| s.fqcn == "net.fabricmc.fabric.api.event.Event" && s.member_name.is_none())
            .expect("Event interface extracted from nested sources jar");
        assert_eq!(
            event_sym.file_path,
            "META-INF/jars/fabric-api-base-2.0.3-sources.jar!/net/fabricmc/fabric/api/event/Event.java"
        );
        assert!(
            event_sym
                .javadoc
                .as_deref()
                .unwrap_or("")
                .contains("Fabric base event contract")
        );

        // Both nested modules' entrypoints must be indexed (not deduplicated away by outer fabric.mod.json)
        // AND fabric-api-base's entrypoint must only appear ONCE (deduplicated between nested bin & src)
        let base_hooks: Vec<_> = extraction
            .hooks
            .iter()
            .filter(|h| h.target_fqcn == "net.fabricmc.fabric.impl.base.BaseInit")
            .collect();
        assert_eq!(base_hooks.len(), 1);
        assert_eq!(
            base_hooks[0].file_path,
            "META-INF/jars/fabric-api-base-2.0.3.jar!/fabric.mod.json"
        );

        let events_hooks: Vec<_> = extraction
            .hooks
            .iter()
            .filter(|h| h.target_fqcn == "net.fabricmc.fabric.impl.events.EventsInit")
            .collect();
        assert_eq!(events_hooks.len(), 1);
        assert_eq!(
            events_hooks[0].file_path,
            "META-INF/jarjar/fabric-events-v1-5.0.0.jar!/fabric.mod.json"
        );

        // Nested resource must be indexed
        assert!(
            extraction
                .resources
                .iter()
                .any(|r| r.namespace == "fabric-api-base" && r.category == "lang")
        );

        // Explicit `jar!/entry` lookup and automatic nested fallback lookup must both succeed
        let direct = read_zip_entry_string(&src_path, &event_sym.file_path)
            .unwrap()
            .expect("direct nested lookup");
        assert!(direct.contains("T invoker();"));

        let fallback = read_zip_entry_string(&src_path, "net/fabricmc/fabric/api/event/Event.java")
            .unwrap()
            .expect("fallback nested lookup");
        assert_eq!(fallback, direct);

        let nested_bytes = read_zip_entry_bytes(&bin_path, "assets/fabric-api-base/lang/en_us.json")
            .unwrap()
            .expect("fallback nested bytes lookup");
        assert_eq!(nested_bytes, br#"{"key.a":"A"}"#);
    }
}
