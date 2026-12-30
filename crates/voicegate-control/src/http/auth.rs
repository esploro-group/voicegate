//! Authentication validation endpoint
//!
//! Validates API keys and returns tenant information.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};

use super::AppState;
use crate::db::RateLimits;

/// Request to validate an API key
#[derive(Debug, Deserialize)]
pub struct ValidateRequest {
    pub api_key: String,
}

/// Response from API key validation
#[derive(Debug, Serialize)]
pub struct ValidateResponse {
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<RateLimitsResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Rate limits in response
#[derive(Debug, Serialize)]
pub struct RateLimitsResponse {
    pub requests_per_minute: i32,
    pub concurrent_streams: i32,
    pub max_audio_duration_seconds: i32,
}

impl From<RateLimits> for RateLimitsResponse {
    fn from(limits: RateLimits) -> Self {
        Self {
            requests_per_minute: limits.requests_per_minute,
            concurrent_streams: limits.concurrent_streams,
            max_audio_duration_seconds: limits.max_audio_duration_seconds,
        }
    }
}

/// Validate an API key and return tenant information
pub async fn validate_api_key(
    State(state): State<AppState>,
    Json(request): Json<ValidateRequest>,
) -> Result<Json<ValidateResponse>, StatusCode> {
    // Look up tenant by API key
    let tenant = match state.db.get_tenant_by_api_key(&request.api_key) {
        Ok(Some(t)) => t,
        Ok(None) => {
            tracing::debug!(api_key_prefix = %&request.api_key[..12.min(request.api_key.len())], "API key not found");
            return Ok(Json(ValidateResponse {
                valid: false,
                tenant_id: None,
                rate_limits: None,
                error: Some("Invalid API key".to_string()),
            }));
        }
        Err(e) => {
            tracing::error!(error = %e, "Database error during API key validation");
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };

    // Check if tenant is active
    if tenant.is_active != 1 {
        return Ok(Json(ValidateResponse {
            valid: false,
            tenant_id: Some(tenant.id),
            rate_limits: None,
            error: Some("Account is inactive".to_string()),
        }));
    }

    // Get rate limits
    let rate_limits = state
        .db
        .get_rate_limits(&tenant.id)
        .ok()
        .flatten()
        .map(RateLimitsResponse::from);

    tracing::debug!(tenant_id = %tenant.id, "API key validated successfully");

    Ok(Json(ValidateResponse {
        valid: true,
        tenant_id: Some(tenant.id),
        rate_limits,
        error: None,
    }))
}
