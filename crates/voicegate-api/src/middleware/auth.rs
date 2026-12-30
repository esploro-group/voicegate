//! Authentication middleware
//!
//! Validates API keys against the Control Plane and extracts tenant information.

use std::sync::Arc;

use axum::{
    Json,
    extract::FromRequestParts,
    http::{StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
};

use voicegate_common::ApiError;

use crate::state::AppState;

/// Authenticated user extracted from request
///
/// A tenant (a desk or team) has no balance: an authenticated request is never
/// refused for the amount of audio already processed. Rate limits still apply.
#[derive(Debug, Clone)]
pub struct AuthenticatedUser {
    pub tenant_id: String,
    #[allow(dead_code)] // kept for handlers that call the control plane on the caller's behalf
    pub api_key: String,
}

impl FromRequestParts<Arc<AppState>> for AuthenticatedUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        // Extract Authorization header
        let auth_header = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| {
                (StatusCode::UNAUTHORIZED, Json(ApiError::unauthorized())).into_response()
            })?;

        // Parse Bearer token
        let token = auth_header.strip_prefix("Bearer ").ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(ApiError::new(
                    "unauthorized",
                    "Invalid Authorization header format",
                )),
            )
                .into_response()
        })?;

        // Quick format validation before calling Control Plane
        if !token.starts_with("voicegate_") {
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(ApiError::new("unauthorized", "Invalid API key format")),
            )
                .into_response());
        }

        // Validate against Control Plane
        let auth_result = state.control.validate_api_key(token).await.map_err(|e| {
            tracing::error!(error = %e, "Control Plane communication error");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ApiError::new(
                    "service_unavailable",
                    "Authentication service unavailable",
                )),
            )
                .into_response()
        })?;

        if !auth_result.valid {
            let error_msg = auth_result.error.as_deref().unwrap_or("Invalid API key");
            return Err((
                StatusCode::UNAUTHORIZED,
                Json(ApiError::new("unauthorized", error_msg)),
            )
                .into_response());
        }

        // Extract tenant info from response
        let tenant_id = auth_result.tenant_id.ok_or_else(|| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new(
                    "internal_error",
                    "Missing tenant ID in auth response",
                )),
            )
                .into_response()
        })?;

        Ok(AuthenticatedUser {
            tenant_id,
            api_key: token.to_string(),
        })
    }
}
