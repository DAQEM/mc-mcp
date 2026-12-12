use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ServeConfig {
    pub database_url: String,
    pub admin_api_token: String,
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    pub allowed_hosts: Vec<String>,
    pub allowed_origins: Vec<String>,
    pub vineflower_xmx: String,
    pub max_concurrent_jobs: usize,
}

impl ServeConfig {
    pub fn from_env() -> Result<Self> {
        let database_url = std::env::var("DATABASE_URL")
            .context("DATABASE_URL environment variable is required")?;
        let admin_api_token = std::env::var("ADMIN_API_TOKEN")
            .context("ADMIN_API_TOKEN environment variable is required")?;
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
        let max_concurrent_jobs = std::env::var("MAX_CONCURRENT_JOBS")
            .unwrap_or_else(|_| "2".to_string())
            .parse::<usize>()
            .unwrap_or(2)
            .max(1);

        Ok(Self {
            database_url,
            admin_api_token,
            data_dir,
            host,
            port,
            allowed_hosts,
            allowed_origins,
            vineflower_xmx,
            max_concurrent_jobs,
        })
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
