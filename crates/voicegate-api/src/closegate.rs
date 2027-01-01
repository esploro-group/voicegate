//! Optional Closegate sign-off for job deletion.
use std::time::Duration;

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::middleware::auth::AuthenticatedUser;

#[derive(Deserialize, Default)]
struct Settings {
    closegate: Option<GateConfig>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GateConfig {
    gate_url: String,
    timeout_ms: u64,
}

#[derive(Clone)]
pub struct Gate {
    url: reqwest::Url,
    client: reqwest::Client,
}

#[derive(Deserialize, Default)]
pub struct DeleteRequest {
    #[serde(default)]
    pub reason: String,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Deny { reason: String, rule_text: String },
    RequiresHumanApproval { request_id: String },
}

#[derive(Deserialize, Serialize)]
pub struct Verdict {
    pub audit_id: u64,
    #[serde(flatten)]
    pub decision: Decision,
}

impl Gate {
    pub fn load() -> anyhow::Result<Option<Self>> {
        let Some(path) = std::env::var_os("VOICEGATE_CONFIG") else {
            return Ok(None);
        };
        let settings: Settings = config::Config::builder()
            .add_source(
                config::File::from(std::path::PathBuf::from(path)).format(config::FileFormat::Toml),
            )
            .build()?
            .try_deserialize()?;
        settings.closegate.map(Self::new).transpose()
    }

    fn new(config: GateConfig) -> anyhow::Result<Self> {
        ensure!(
            config.timeout_ms > 0,
            "closegate timeout_ms must be positive"
        );
        let base = reqwest::Url::parse(&config.gate_url)?;
        ensure!(
            matches!(base.scheme(), "http" | "https"),
            "invalid closegate URL"
        );
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(config.timeout_ms))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            url: base.join("/gate/tool-call")?,
            client,
        })
    }

    /// Persist the decision before letting any deletion proceed.
    pub async fn check(
        &self,
        user: &AuthenticatedUser,
        job_id: &str,
        request: DeleteRequest,
        persist: impl AsyncFnOnce(serde_json::Value) -> anyhow::Result<()>,
    ) -> anyhow::Result<Decision> {
        let key_id = user
            .key_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .context("missing authenticated key ID")?;
        let actor = format!("service:{key_id}");
        let input = json!({"job_id":job_id, "tenant":user.tenant_id, "reason":request.reason});
        let response = self.client.post(self.url.clone())
            .header("X-Actor-Id", &actor)
            .json(&json!({"tool_name":"voicegate.delete_job", "tool_input":input, "harness":"voicegate"}))
            .send().await?;
        ensure!(
            response.status().is_success(),
            "closegate returned {}",
            response.status()
        );
        let verdict: Verdict = response.json().await?;
        if let Decision::RequiresHumanApproval { request_id } = &verdict.decision {
            ensure!(!request_id.trim().is_empty(), "empty approval request ID");
        }
        persist(
            json!({"actor":actor, "tool_input":input, "closegate":verdict,
                      "recorded_at":chrono::Utc::now()}),
        )
        .await?;
        Ok(verdict.decision)
    }
}

#[cfg(test)]
pub(crate) mod tests;
