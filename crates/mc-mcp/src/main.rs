use anyhow::Result;
use axum::{Router, http::StatusCode, middleware, response::IntoResponse, routing::get};
use clap::{Parser, Subcommand};
use mc_mcp::{
    api::{self, AppState},
    auth::{self, AuthState},
    config::ServeConfig,
    db::{self, jobs::JobEventBus},
    mcp,
    oidc::OidcClient,
    workers::WorkerPool,
};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tower_http::limit::RequestBodyLimitLayer;
use tracing_subscriber::{EnvFilter, fmt};

#[derive(Debug, Parser)]
#[command(name = "mc-mcp", version, about = "Remote Minecraft 26.x Modding MCP Server & Watcher")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run the HTTP server hosting /mcp, /api/*, embedded Web UI, and background indexing workers.
    Serve,
    /// Watch local common/fabric/neoforge folders and sync uncommitted edits to a remote mc-mcp server.
    Watch {
        /// Remote mc-mcp server base URL (e.g. https://mc-mcp.example.com)
        #[arg(long, env = "MC_MCP_SERVER")]
        server: Option<String>,
        /// Bearer token with sync scope
        #[arg(long, env = "MC_MCP_TOKEN")]
        token: String,
        /// Target profile slug on the remote server
        #[arg(long, env = "MC_MCP_PROFILE")]
        profile: Option<String>,
        /// Project root directory (defaults to current working directory)
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// Run initial sync and exit without watching
        #[arg(long, default_value_t = false)]
        once: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Emit all structured logs exclusively to stderr via tracing
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,mc_mcp=debug"));
    fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(filter)
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve => run_serve().await,
        Commands::Watch {
            server,
            token,
            profile,
            dir,
            once,
        } => {
            mc_mcp::watch::run_watch(mc_mcp::watch::WatchOptions {
                server,
                token,
                profile,
                dir,
                once,
            })
            .await
        }
    }
}

async fn run_serve() -> Result<()> {
    let cfg = ServeConfig::from_env()?;
    tokio::fs::create_dir_all(&cfg.data_dir).await?;

    let pool = db::init_pool(&cfg.database_url).await?;
    let bus = JobEventBus::new(256);
    let worker = WorkerPool::new(
        pool.clone(),
        bus.clone(),
        cfg.data_dir.clone(),
        cfg.vineflower_xmx.clone(),
        cfg.max_concurrent_jobs,
    )?;

    if let Err(err) = worker.recover_interrupted_jobs().await {
        tracing::error!(error = %err, "failed to recover interrupted indexing jobs on startup");
    }

    let oidc_client = match cfg.oidc.clone() {
        Some(oidc_cfg) => {
            tracing::info!(
                provider = %oidc_cfg.provider_name,
                issuer = %oidc_cfg.issuer_url,
                "OIDC authentication enabled"
            );
            Some(OidcClient::new(oidc_cfg)?)
        }
        None => None,
    };

    let auth_state = Arc::new(AuthState {
        pool: pool.clone(),
        admin_api_token: cfg.admin_api_token.clone(),
        public_url: cfg.public_url.clone(),
        oidc: oidc_client,
        session_ttl_hours: cfg.session_ttl_hours,
        cookie_secure: cfg.cookie_secure,
        allowed_hosts: cfg.allowed_hosts.clone(),
        allowed_origins: cfg.allowed_origins.clone(),
    });

    let app_state = AppState {
        pool: pool.clone(),
        worker: worker.clone(),
        bus,
        auth: auth_state.clone(),
    };

    let mcp_router = mcp::build_mcp_service(
        worker,
        cfg.allowed_hosts.clone(),
        cfg.allowed_origins.clone(),
    )
    .layer(middleware::from_fn_with_state(
        auth_state.clone(),
        auth::require_mcp_auth,
    ))
    .layer(middleware::from_fn_with_state(
        auth_state.clone(),
        auth::host_origin_guard,
    ));

    let api_router = api::build_api_router(app_state);

    let health_pool = pool.clone();
    let app = Router::new()
        .route(
            "/healthz",
            get(move || {
                let p = health_pool.clone();
                async move {
                    match db::health_check(&p).await {
                        Ok(()) => (
                            StatusCode::OK,
                            axum::Json(serde_json::json!({
                                "status": "ok",
                                "version": env!("CARGO_PKG_VERSION"),
                            })),
                        )
                            .into_response(),
                        Err(err) => (
                            StatusCode::SERVICE_UNAVAILABLE,
                            axum::Json(serde_json::json!({
                                "status": "error",
                                "error": err.to_string(),
                            })),
                        )
                            .into_response(),
                    }
                }
            }),
        )
        .nest("/mcp", mcp_router)
        .nest("/api", api_router)
        .fallback(api::serve_embedded_spa)
        .layer(RequestBodyLimitLayer::new(32 * 1024 * 1024));

    let addr: SocketAddr = format!("{}:{}", cfg.host, cfg.port).parse()?;
    tracing::info!(%addr, "mc-mcp server listening");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
