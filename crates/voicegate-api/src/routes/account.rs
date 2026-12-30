//! Account routes
//!
//! Endpoints:
//! - GET /account - Contact email and usage totals for the caller's tenant

use std::sync::Arc;

use axum::{Json, Router, extract::State, http::StatusCode, response::IntoResponse, routing::get};

use crate::handlers;
use crate::middleware::auth::AuthenticatedUser;
use crate::state::AppState;
use voicegate_common::{ApiError, VoicegateError};

pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/account", get(get_account))
}

/// GET /account - Contact email and audio processed, by engine and model
async fn get_account(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    handlers::account::get_account(&state, &user.tenant_id)
        .await
        .map(Json)
        .map_err(|e| {
            let status = match e {
                VoicegateError::NotFound(_) => StatusCode::NOT_FOUND,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (status, Json(e.into()))
        })
}
