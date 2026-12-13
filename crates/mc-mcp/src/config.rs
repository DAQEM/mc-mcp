use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct OidcConfig {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub redirect_uri: Option<String>,
    pub scopes: String,
    pub provider_name: String,
}

#[derive(Debug, Clone)]
pub struct ServeConfig {
    pub database_url: String,
    pub admin_api_token: Option<String>,
    pub public_url: Option<String>,
    pub oidc: Option<OidcConfig>,
    pub session_ttl_hours: i64,
    pub cookie_secure: Option<bool>,
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub vineflower_xmx: String,
    pub vineflower_threads: Option<usize>,
    pub max_concurrent_jobs: usize,
    pub local_workers: bool,
}

impl ServeConfig {
    pub fn from_env() -> Result<Self> {
        let database_url = std::env::var("DATABASE_URL")
            .context("DATABASE_URL environment variable is required")?;
        let admin_api_token = non_empty_env("ADMIN_API_TOKEN");
        let public_url = non_empty_env("PUBLIC_URL");
        let oidc = OidcConfig::from_env()?;

        if admin_api_token.is_none() && oidc.is_none() {
            bail!(
                "Either ADMIN_API_TOKEN or OIDC_ISSUER_URL (+ OIDC_CLIENT_ID) must be configured"
            );
        }

        let session_ttl_hours = std::env::var("SESSION_TTL_HOURS")
            .ok()
            .and_then(|v| v.trim().parse::<i64>().ok())
            .unwrap_or(168)
            .max(1);
        let cookie_secure = parse_opt_bool_env("COOKIE_SECURE");

        let data_dir = PathBuf::from(
            std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".to_string()),
        );
        let host = std::env::var("HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
        let port = std::env::var("PORT")
            .unwrap_or_else(|_| "8080".to_string())
            .parse::<u16>()
            .context("invalid PORT")?;
        let allowed_hosts = parse_csv_env("ALLOWED_HOSTS", "localhost,127.0.0.1");
        let allowed_origins = parse_csv_env("ALLOWED_ORIGINS", "");
        let vineflower_xmx =
            std::env::var("VINEFLOWER_XMX").unwrap_or_else(|_| "4G".to_string());
        let vineflower_threads = non_empty_env("VINEFLOWER_THREADS")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n >= 1);
        let max_concurrent_jobs = std::env::var("MAX_CONCURRENT_JOBS")
            .unwrap_or_else(|_| "2".to_string())
            .parse::<usize>()
            .unwrap_or(2)
            .max(1);
        let local_workers = parse_opt_bool_env("LOCAL_WORKERS").unwrap_or(true);

        Ok(Self {
            database_url,
            admin_api_token,
            public_url,
            oidc,
            session_ttl_hours,
            cookie_secure,
            data_dir,
            host,
            port,
            allowed_hosts,
            allowed_origins,
            vineflower_xmx,
            vineflower_threads,
            max_concurrent_jobs,
            local_workers,
        })
    }
}

impl OidcConfig {
    pub fn from_env() -> Result<Option<Self>> {
        let Some(issuer_url) = non_empty_env("OIDC_ISSUER_URL") else {
            return Ok(None);
        };
        let client_id = non_empty_env("OIDC_CLIENT_ID")
            .context("OIDC_CLIENT_ID is required when OIDC_ISSUER_URL is set")?;
        let client_secret = non_empty_env("OIDC_CLIENT_SECRET");
        let redirect_uri = non_empty_env("OIDC_REDIRECT_URI");
        let scopes = non_empty_env("OIDC_SCOPES")
            .unwrap_or_else(|| "openid profile email".to_string());
        let provider_name = non_empty_env("OIDC_PROVIDER_NAME").unwrap_or_else(|| {
            if issuer_url.to_ascii_lowercase().contains("authentik") {
                "Authentik".to_string()
            } else {
                "OIDC".to_string()
            }
        });

        Ok(Some(Self {
            issuer_url,
            client_id,
            client_secret,
            redirect_uri,
            scopes,
            provider_name,
        }))
    }
}

fn non_empty_env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_opt_bool_env(name: &str) -> Option<bool> {
    match non_empty_env(name)?.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_csv_env(name: &str, default_val: &str) -> Vec<String> {
    std::env::var(name)
        .unwrap_or_else(|_| default_val.to_string())
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Optional `mc-mcp.toml` configuration file for `mc-mcp watch`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WatchProjectConfig {
    pub server: Option<String>,
    pub profile: Option<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    pub project_name: Option<String>,
}

impl WatchProjectConfig {
    /// Load `mc-mcp.toml` if present, otherwise inspect `settings.gradle(.kts)` and directory layout
    /// to auto-detect `common`, `fabric`, `neoforge` modules.
    pub fn load_or_detect(root: &Path) -> Self {
        let config_path = root.join("mc-mcp.toml");
        let mut cfg = if config_path.is_file() {
            std::fs::read_to_string(&config_path)
                .ok()
                .and_then(|s| toml::from_str::<Self>(&s).ok())
                .unwrap_or_default()
        } else {
            Self::default()
        };

        if cfg.modules.is_empty() {
            cfg.modules = detect_modules(root);
        }
        if cfg.project_name.is_none() {
            cfg.project_name = detect_gradle_project_name(root).or_else(|| {
                root.file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.to_string())
            });
        }
        cfg
    }
}

fn detect_modules(root: &Path) -> Vec<String> {
    let mut modules = Vec::new();
    for candidate in ["common", "fabric", "neoforge"] {
        let dir = root.join(candidate);
        if dir.is_dir() && (dir.join("src").is_dir() || dir.join("build.gradle").is_file() || dir.join("build.gradle.kts").is_file()) {
            modules.push(candidate.to_string());
        }
    }
    if modules.is_empty() {
        // Fallback: parse include(...) from settings.gradle / settings.gradle.kts
        for settings_file in ["settings.gradle", "settings.gradle.kts"] {
            if let Ok(content) = std::fs::read_to_string(root.join(settings_file)) {
                for candidate in ["common", "fabric", "neoforge"] {
                    if content.contains(&format!("\"{candidate}\""))
                        || content.contains(&format!("'{candidate}'"))
                        || content.contains(&format!(":{candidate}"))
                    {
                        if root.join(candidate).is_dir() {
                            modules.push(candidate.to_string());
                        }
                    }
                }
            }
        }
    }
    if modules.is_empty() && root.join("src").is_dir() {
        modules.push("common".to_string());
    }
    modules
}

fn detect_gradle_project_name(root: &Path) -> Option<String> {
    for settings_file in ["settings.gradle", "settings.gradle.kts"] {
        if let Ok(content) = std::fs::read_to_string(root.join(settings_file)) {
            for line in content.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("rootProject.name")
                    && let Some((_, val)) = rest.split_once('=')
                {
                    let name = val.trim().trim_matches(|c| c == '"' || c == '\'');
                    if !name.is_empty() {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }
    None
}
