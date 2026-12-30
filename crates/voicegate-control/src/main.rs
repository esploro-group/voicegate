//! Voicegate Control Plane
//!
//! Manages tenants, API keys, usage tracking, and analytics.
//! Uses SQLite for operational data and DuckDB for analytics.
//!
//! Also exposes an internal HTTP API for service-to-service communication
//! with the API Gateway and Worker.

// Tenant, quota and reporting helpers here are scaffolding for the tenant CLI (#18)
// and are not all called yet.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use tokio::signal;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

mod analytics;
mod db;
mod http;
mod maintenance;
mod tenants;

use db::Database;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Initialize tracing
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "voicegate_control=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer())
        .init();

    tracing::info!(
        "Starting Voicegate Control Plane v{}",
        voicegate_common::VOICEGATE_VERSION
    );

    // Initialize database
    let db_path =
        std::env::var("VOICEGATE_DB_PATH").unwrap_or_else(|_| "/data/voicegate.db".to_string());
    let db = Arc::new(Database::new(&db_path)?);

    // Run migrations
    db.migrate()?;

    tracing::info!(db_path = %db_path, "Database initialized");

    // Open the analytics database (usage rollups) and bring its schema up to date
    let analytics_path = std::env::var("VOICEGATE_ANALYTICS_PATH")
        .unwrap_or_else(|_| "/data/analytics.duckdb".to_string());
    let analytics = Arc::new(Mutex::new(analytics::Analytics::new(&analytics_path)?));

    tracing::info!(analytics_path = %analytics_path, "Analytics database initialized");

    // Start maintenance tasks
    let db_clone = db.clone();
    let maintenance_handle =
        tokio::spawn(async move { maintenance::run_maintenance_loop(db_clone).await });

    // Start analytics aggregation
    let db_clone = db.clone();
    let analytics_clone = analytics.clone();
    let analytics_handle =
        tokio::spawn(
            async move { analytics::run_aggregation_loop(db_clone, analytics_clone).await },
        );

    // Start internal HTTP API server
    let internal_port: u16 = std::env::var("VOICEGATE_INTERNAL_API_PORT")
        .unwrap_or_else(|_| "8081".to_string())
        .parse()
        .unwrap_or(8081);

    let internal_secret = std::env::var("VOICEGATE_INTERNAL_SECRET").unwrap_or_else(|_| {
        tracing::warn!("VOICEGATE_INTERNAL_SECRET not set, using default (INSECURE)");
        "dev-internal-secret".to_string()
    });

    let db_clone = db.clone();
    let http_handle = tokio::spawn(async move {
        if let Err(e) = http::run_server(db_clone, analytics, internal_port, internal_secret).await
        {
            tracing::error!(error = %e, "Internal HTTP server failed");
        }
    });

    // Wait for shutdown signal
    shutdown_signal().await;

    tracing::info!("Shutdown signal received, stopping control plane...");

    maintenance_handle.abort();
    analytics_handle.abort();
    http_handle.abort();

    tracing::info!("Control plane stopped");

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
