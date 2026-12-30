//! Internal HTTP API for Control Plane
//!
//! Exposes internal endpoints for API Gateway and Worker communication.

use std::sync::{Arc, Mutex};

use axum::{
    Router, middleware,
    routing::{get, post},
};
use tower_http::trace::TraceLayer;

use crate::analytics::Analytics;
use crate::db::Database;
use crate::tenants::TenantService;

mod auth;
mod internal_auth;
mod limits;
mod usage;

/// Shared state for HTTP handlers
#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Database>,
    pub tenants: Arc<TenantService>,
}

/// Create the HTTP router for internal API
pub fn create_router(
    db: Arc<Database>,
    analytics: Arc<Mutex<Analytics>>,
    internal_secret: String,
) -> Router {
    let tenants = Arc::new(TenantService::new(db.clone(), analytics));
    let state = AppState { db, tenants };

    Router::new()
        // Health check (no auth required)
        .route("/internal/health", get(health_check))
        // Auth endpoints
        .route("/internal/auth/validate", post(auth::validate_api_key))
        // Rate limit endpoints
        .route("/internal/limits/check", post(limits::check_limits))
        // Usage endpoints
        .route("/internal/usage/record", post(usage::record_usage))
        .route("/internal/account", post(usage::get_account))
        // Apply internal auth middleware to all routes except health
        .layer(middleware::from_fn_with_state(
            internal_secret,
            internal_auth::verify_internal_auth,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Health check endpoint
async fn health_check() -> &'static str {
    "ok"
}

/// Run the internal HTTP server
pub async fn run_server(
    db: Arc<Database>,
    analytics: Arc<Mutex<Analytics>>,
    port: u16,
    internal_secret: String,
) -> anyhow::Result<()> {
    let app = create_router(db, analytics, internal_secret);

    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{}", port)).await?;

    tracing::info!(port = port, "Internal HTTP API listening");

    axum::serve(listener, app).await?;

    Ok(())
}
