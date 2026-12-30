//! Usage endpoints
//!
//! The worker records each completed job's audio duration and the engine and
//! model that produced the transcript. The API gateway reads a tenant's totals
//! for `GET /account`. Nothing here refuses or limits a job: rate limits are in
//! `limits.rs`.

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use voicegate_common::Account;

use super::AppState;
use crate::db::NewUsage;

fn unknown() -> String {
    "unknown".to_string()
}

/// Request to record usage
#[derive(Debug, Deserialize)]
pub struct RecordUsageRequest {
    pub tenant_id: String,
    pub job_id: String,
    pub duration_seconds: f64,
    /// Engine from the transcript's `metadata.asr.engine`. Defaults to
    /// `unknown` for workers that predate it.
    #[serde(default = "unknown")]
    pub engine: String,
    /// Model id from `metadata.asr.model_id`. Defaults to `unknown`.
    #[serde(default = "unknown")]
    pub model_id: String,
    /// Model revision from `metadata.asr.model_revision`, when known
    #[serde(default)]
    pub model_revision: Option<String>,
    #[serde(default)]
    pub processing_time_ms: Option<i64>,
    #[serde(default)]
    pub status: Option<String>,
}

/// Response from usage recording
#[derive(Debug, Serialize)]
pub struct RecordUsageResponse {
    pub recorded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Record the audio duration, engine and model of a completed job
pub async fn record_usage(
    State(state): State<AppState>,
    Json(request): Json<RecordUsageRequest>,
) -> Result<Json<RecordUsageResponse>, StatusCode> {
    // Only record usage for completed jobs
    let status = request.status.as_deref().unwrap_or("completed");
    if status == "failed" {
        // Failed jobs are not counted
        return Ok(Json(RecordUsageResponse {
            recorded: true,
            error: None,
        }));
    }

    if let Err(e) = state.db.record_usage(&NewUsage {
        tenant_id: &request.tenant_id,
        job_id: &request.job_id,
        duration_seconds: request.duration_seconds,
        engine: &request.engine,
        model_id: &request.model_id,
        model_revision: request.model_revision.as_deref(),
    }) {
        tracing::error!(error = %e, "Failed to record usage");
        return Ok(Json(RecordUsageResponse {
            recorded: false,
            error: Some("Failed to record usage".to_string()),
        }));
    }

    tracing::info!(
        tenant_id = %request.tenant_id,
        job_id = %request.job_id,
        duration = request.duration_seconds,
        engine = %request.engine,
        model_id = %request.model_id,
        "Usage recorded"
    );

    Ok(Json(RecordUsageResponse {
        recorded: true,
        error: None,
    }))
}

/// Request for a tenant's account
#[derive(Debug, Deserialize)]
pub struct AccountRequest {
    pub tenant_id: String,
}

/// A tenant's contact email and usage totals, by engine and model
pub async fn get_account(
    State(state): State<AppState>,
    Json(request): Json<AccountRequest>,
) -> Result<Json<Account>, StatusCode> {
    match state.tenants.get_account(&request.tenant_id) {
        Ok(Some(account)) => Ok(Json(account)),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(e) => {
            tracing::error!(error = %e, "Failed to read account usage");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::analytics::Analytics;
    use crate::db::Database;
    use crate::http::{auth, limits};
    use crate::tenants::TenantService;

    fn state() -> AppState {
        let db = Arc::new(Database::new(":memory:").unwrap());
        db.migrate().unwrap();
        let analytics = Arc::new(Mutex::new(Analytics::open_in_memory().unwrap()));
        AppState {
            tenants: Arc::new(TenantService::new(db.clone(), analytics)),
            db,
        }
    }

    #[tokio::test]
    async fn job_is_accepted_for_a_tenant_with_no_balance() {
        let state = state();
        // The tenants table has no balance at all
        let (tenant_id, api_key) = state.db.create_tenant("rates-desk@example.com").unwrap();

        let Json(validated) = auth::validate_api_key(
            State(state.clone()),
            Json(auth::ValidateRequest { api_key }),
        )
        .await
        .unwrap();
        assert!(validated.valid);
        assert_eq!(validated.tenant_id.as_deref(), Some(tenant_id.as_str()));
        let json = serde_json::to_value(&validated).unwrap();
        for removed in ["plan", "balance_seconds", "free_balance_seconds"] {
            assert!(json.get(removed).is_none(), "{removed} in {json}");
        }

        // A long recording is still within the default per-file limit
        let Json(check) = limits::check_limits(
            State(state.clone()),
            Json(limits::CheckLimitsRequest {
                tenant_id: tenant_id.clone(),
                action: "job_submit".to_string(),
                estimated_duration_seconds: Some(3.0 * 3600.0),
            }),
        )
        .await
        .unwrap();
        assert!(check.allowed, "{:?}", check.reason);

        let Json(recorded) = record_usage(
            State(state.clone()),
            Json(RecordUsageRequest {
                tenant_id: tenant_id.clone(),
                job_id: "job_1".to_string(),
                duration_seconds: 3.0 * 3600.0,
                engine: "tinyasr".to_string(),
                model_id: "en-ru-uk".to_string(),
                model_revision: Some("rev1".to_string()),
                processing_time_ms: None,
                status: Some("completed".to_string()),
            }),
        )
        .await
        .unwrap();
        assert!(recorded.recorded);
        let json = serde_json::to_value(&recorded).unwrap();
        assert!(json.get("remaining_balance_seconds").is_none());

        let Json(account) = get_account(
            State(state.clone()),
            Json(AccountRequest {
                tenant_id: tenant_id.clone(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(account.email, "rates-desk@example.com");
        assert_eq!(account.usage.total_duration_seconds, 3.0 * 3600.0);
        assert_eq!(account.usage.job_count, 1);
        assert_eq!(account.usage.by_model[0].engine, "tinyasr");
    }

    #[test]
    fn usage_from_an_older_worker_is_still_accepted() {
        let request: RecordUsageRequest = serde_json::from_value(serde_json::json!({
            "tenant_id": "tenant_rates",
            "job_id": "job_1",
            "duration_seconds": 12.5,
            "model_tier": "standard",
            "status": "completed"
        }))
        .unwrap();
        assert_eq!(request.engine, "unknown");
        assert_eq!(request.model_id, "unknown");
        assert_eq!(request.model_revision, None);
    }

    #[tokio::test]
    async fn account_for_unknown_tenant_is_not_found() {
        let result = get_account(
            State(state()),
            Json(AccountRequest {
                tenant_id: "tenant_missing".to_string(),
            }),
        )
        .await;
        assert_eq!(result.unwrap_err(), StatusCode::NOT_FOUND);
    }
}
