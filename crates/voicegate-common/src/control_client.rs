//! Control Plane HTTP Client
//!
//! Client for communicating with the Voicegate Control Plane internal API.

use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::{Account, AsrProvenance};

/// Control Plane client for internal API communication
#[derive(Clone)]
pub struct ControlPlaneClient {
    client: Client,
    base_url: String,
    internal_secret: String,
}

impl ControlPlaneClient {
    /// Create a new Control Plane client
    pub fn new(base_url: &str, internal_secret: &str) -> Self {
        Self {
            client: Client::new(),
            base_url: base_url.trim_end_matches('/').to_string(),
            internal_secret: internal_secret.to_string(),
        }
    }

    /// Validate an API key and return tenant information
    pub async fn validate_api_key(
        &self,
        api_key: &str,
    ) -> Result<AuthValidateResponse, ControlPlaneError> {
        let url = format!("{}/internal/auth/validate", self.base_url);

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.internal_secret))
            .json(&AuthValidateRequest {
                api_key: api_key.to_string(),
            })
            .send()
            .await
            .map_err(|e| ControlPlaneError::Connection(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ControlPlaneError::Request(format!(
                "HTTP {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            )));
        }

        response
            .json::<AuthValidateResponse>()
            .await
            .map_err(|e| ControlPlaneError::Parse(e.to_string()))
    }

    /// Check rate limits for an action
    pub async fn check_rate_limits(
        &self,
        tenant_id: &str,
        action: &str,
        estimated_duration: Option<f64>,
    ) -> Result<RateLimitCheckResponse, ControlPlaneError> {
        let url = format!("{}/internal/limits/check", self.base_url);

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.internal_secret))
            .json(&RateLimitCheckRequest {
                tenant_id: tenant_id.to_string(),
                action: action.to_string(),
                estimated_duration_seconds: estimated_duration,
            })
            .send()
            .await
            .map_err(|e| ControlPlaneError::Connection(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ControlPlaneError::Request(format!(
                "HTTP {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            )));
        }

        response
            .json::<RateLimitCheckResponse>()
            .await
            .map_err(|e| ControlPlaneError::Parse(e.to_string()))
    }

    /// Record usage after job completion
    ///
    /// `asr` is the engine and model that produced the transcript (its
    /// `metadata.asr`), so usage can be reported per engine and model.
    pub async fn record_usage(
        &self,
        tenant_id: &str,
        job_id: &str,
        duration_seconds: f64,
        asr: &AsrProvenance,
        processing_time_ms: Option<i64>,
        status: &str,
    ) -> Result<RecordUsageResponse, ControlPlaneError> {
        let url = format!("{}/internal/usage/record", self.base_url);

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.internal_secret))
            .json(&RecordUsageRequest {
                tenant_id: tenant_id.to_string(),
                job_id: job_id.to_string(),
                duration_seconds,
                engine: asr.engine.clone(),
                model_id: asr.model_id.clone(),
                model_revision: asr.model_revision.clone(),
                processing_time_ms,
                status: Some(status.to_string()),
            })
            .send()
            .await
            .map_err(|e| ControlPlaneError::Connection(e.to_string()))?;

        if !response.status().is_success() {
            return Err(ControlPlaneError::Request(format!(
                "HTTP {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            )));
        }

        response
            .json::<RecordUsageResponse>()
            .await
            .map_err(|e| ControlPlaneError::Parse(e.to_string()))
    }

    /// Get the account (contact email and usage totals) for a tenant
    pub async fn get_account(&self, tenant_id: &str) -> Result<Account, ControlPlaneError> {
        let url = format!("{}/internal/account", self.base_url);

        let response = self
            .client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.internal_secret))
            .json(&AccountRequest {
                tenant_id: tenant_id.to_string(),
            })
            .send()
            .await
            .map_err(|e| ControlPlaneError::Connection(e.to_string()))?;

        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(ControlPlaneError::NotFound(format!(
                "tenant {tenant_id} not found"
            )));
        }

        if !response.status().is_success() {
            return Err(ControlPlaneError::Request(format!(
                "HTTP {}: {}",
                response.status(),
                response.text().await.unwrap_or_default()
            )));
        }

        response
            .json::<Account>()
            .await
            .map_err(|e| ControlPlaneError::Parse(e.to_string()))
    }

    /// Check health of the Control Plane
    pub async fn health_check(&self) -> Result<bool, ControlPlaneError> {
        let url = format!("{}/internal/health", self.base_url);

        let response = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| ControlPlaneError::Connection(e.to_string()))?;

        Ok(response.status().is_success())
    }
}

/// Error type for Control Plane client operations
#[derive(Debug, thiserror::Error)]
pub enum ControlPlaneError {
    #[error("Connection error: {0}")]
    Connection(String),

    #[error("Request failed: {0}")]
    Request(String),

    #[error("Failed to parse response: {0}")]
    Parse(String),

    #[error("Not found: {0}")]
    NotFound(String),
}

// Request/Response types

#[derive(Debug, Serialize)]
struct AuthValidateRequest {
    api_key: String,
}

/// Response from API key validation
#[derive(Debug, Clone, Deserialize)]
pub struct AuthValidateResponse {
    pub valid: bool,
    pub tenant_id: Option<String>,
    pub rate_limits: Option<RateLimitsInfo>,
    pub error: Option<String>,
}

/// Rate limits information
#[derive(Debug, Clone, Deserialize)]
pub struct RateLimitsInfo {
    pub requests_per_minute: i32,
    pub concurrent_streams: i32,
    pub max_audio_duration_seconds: i32,
}

#[derive(Debug, Serialize)]
struct RateLimitCheckRequest {
    tenant_id: String,
    action: String,
    estimated_duration_seconds: Option<f64>,
}

/// Response from rate limit check
#[derive(Debug, Clone, Deserialize)]
pub struct RateLimitCheckResponse {
    pub allowed: bool,
    pub reason: Option<String>,
    pub retry_after_seconds: Option<i32>,
}

#[derive(Debug, Serialize)]
struct RecordUsageRequest {
    tenant_id: String,
    job_id: String,
    duration_seconds: f64,
    engine: String,
    model_id: String,
    model_revision: Option<String>,
    processing_time_ms: Option<i64>,
    status: Option<String>,
}

/// Response from usage recording
#[derive(Debug, Clone, Deserialize)]
pub struct RecordUsageResponse {
    pub recorded: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
struct AccountRequest {
    tenant_id: String,
}
