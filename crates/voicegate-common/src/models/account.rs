//! Account and usage models
//!
//! voicegate runs inside the firm's own tenancy, so a tenant (a desk or a team)
//! has no balance to draw down. The control plane records how much audio each
//! tenant processed, on which engine and model, for capacity planning and
//! internal reporting.

use rkyv::{Archive, Deserialize, Serialize};
use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};

/// Account information returned by `GET /account`
#[derive(
    Debug, Clone, PartialEq, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize,
)]
pub struct Account {
    /// Contact email recorded for the tenant
    pub email: String,

    /// Audio processed by the tenant since it was created
    pub usage: AccountUsage,
}

/// Usage totals for one tenant
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    SerdeSerialize,
    SerdeDeserialize,
    Archive,
    Serialize,
    Deserialize,
)]
pub struct AccountUsage {
    /// Seconds of audio transcribed, over all engines and models
    pub total_duration_seconds: f64,

    /// Completed jobs, over all engines and models
    pub job_count: i64,

    /// The same totals split by engine, model id and model revision
    #[serde(default)]
    pub by_model: Vec<ModelUsage>,
}

impl AccountUsage {
    /// Build totals from per-model rows
    pub fn from_models(by_model: Vec<ModelUsage>) -> Self {
        Self {
            total_duration_seconds: by_model.iter().map(|m| m.duration_seconds).sum(),
            job_count: by_model.iter().map(|m| m.job_count).sum(),
            by_model,
        }
    }
}

/// Usage for one engine and model
#[derive(
    Debug, Clone, PartialEq, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize,
)]
pub struct ModelUsage {
    /// Engine name, as in a transcript's `metadata.asr.engine` (`tinyasr`, `whisper`)
    pub engine: String,

    /// Model identifier, as in `metadata.asr.model_id`
    pub model_id: String,

    /// Model revision, as in `metadata.asr.model_revision`, when known
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,

    /// Seconds of audio transcribed with this model
    pub duration_seconds: f64,

    /// Completed jobs with this model
    pub job_count: i64,
}

/// Internal tenant data stored in SQLite
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct Tenant {
    /// Tenant ID
    pub id: String,

    /// Contact email
    pub email: String,

    /// Hashed API key
    pub api_key_hash: String,

    /// Monthly rate limit (minutes)
    pub monthly_limit_minutes: Option<i64>,

    /// Is account active
    pub is_active: bool,

    /// Creation timestamp (Unix epoch seconds)
    pub created_at: i64,

    /// Last updated timestamp
    pub updated_at: i64,
}

impl Tenant {
    /// Build the `GET /account` response from this tenant and its usage totals
    pub fn to_account(&self, usage: AccountUsage) -> Account {
        Account {
            email: self.email.clone(),
            usage,
        }
    }
}

/// One completed job, as the worker reports it to the control plane
#[derive(Debug, Clone, PartialEq, SerdeSerialize, SerdeDeserialize)]
pub struct UsageRecord {
    /// Tenant ID (the desk or team that submitted the job)
    pub tenant_id: String,

    /// Job ID
    pub job_id: String,

    /// Audio duration in seconds
    pub duration_seconds: f64,

    /// Engine name, from the transcript's `metadata.asr.engine`
    pub engine: String,

    /// Model identifier, from `metadata.asr.model_id`
    pub model_id: String,

    /// Model revision, from `metadata.asr.model_revision`, when known
    pub model_revision: Option<String>,

    /// Timestamp (Unix epoch seconds)
    pub timestamp: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_json_has_usage_and_no_balance_fields() {
        let account = Account {
            email: "desk@example.com".to_string(),
            usage: AccountUsage::from_models(vec![
                ModelUsage {
                    engine: "tinyasr".to_string(),
                    model_id: "en-ru-uk".to_string(),
                    model_revision: Some("abc123".to_string()),
                    duration_seconds: 5400.0,
                    job_count: 3,
                },
                ModelUsage {
                    engine: "whisper".to_string(),
                    model_id: "ggml-large-v3-turbo".to_string(),
                    model_revision: None,
                    duration_seconds: 1800.0,
                    job_count: 1,
                },
            ]),
        };

        let json = serde_json::to_value(&account).unwrap();
        assert_eq!(json["usage"]["total_duration_seconds"], 7200.0);
        assert_eq!(json["usage"]["job_count"], 4);
        assert_eq!(json["usage"]["by_model"][0]["model_revision"], "abc123");
        assert!(json["usage"]["by_model"][1].get("model_revision").is_none());
        for removed in [
            "plan",
            "balance_seconds",
            "balance_minutes",
            "free_balance_seconds",
        ] {
            assert!(json.get(removed).is_none(), "{removed} is still serialized");
        }

        let back: Account = serde_json::from_value(json).unwrap();
        assert_eq!(back, account);
    }
}
