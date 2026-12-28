mod access_handlers;
mod admin_handlers;
mod assistant_handlers;
mod atlas_handlers;
mod auth_handlers;
mod client_handlers;
mod collector_handlers;
mod consent_handlers;
mod erp_proxy;
mod files_extra_handlers;
mod files_handlers;
mod fpa;
mod fpa_handlers;
mod legal_handlers;
mod member_handlers;
mod messenger_handlers;
mod mhub_handlers;
mod middleware;
mod ops;
mod ops_handlers;
mod passkey_handlers;
mod product_spaces_handlers;
mod programs_handlers;
mod push_handlers;
mod review_engine;
mod review_handlers;
mod router;
mod sql_handlers;
mod token_handlers;
mod whiteboard_relay;
mod wiki_handlers;

use std::net::SocketAddr;
use std::path::PathBuf;

use moa_core::AppConfig;
use moa_db::Database;
use router::{build_router, AppState};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let env_path = std::env::var("MOA_ENV_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".env"));

    let config = match AppConfig::load_from_file(&env_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!(path = %env_path.display(), error = %err, "failed to load MOA configuration");
            std::process::exit(1);
        }
    };

    let db = match Database::connect_lazy(&config) {
        Ok(db) => db,
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize PostgreSQL pool");
            std::process::exit(1);
        }
    };

    let bind_addr = config.bind_addr.clone();
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(l) => l,
        Err(err) => {
            tracing::error!(bind_addr = %bind_addr, error = %err, "failed to bind TCP listener");
            std::process::exit(1);
        }
    };

    tracing::info!(
        bind_addr = %bind_addr,
        app_url = %config.app_url,
        "moa-server listening"
    );

    let app = build_router(AppState::new(config, db));
    if let Err(err) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        tracing::error!(error = %err, "server error");
        std::process::exit(1);
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sig) = signal(SignalKind::terminate()) {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
