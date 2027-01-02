//! Client for regulus's `POST /v1/check`

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::ensure;
use serde::Deserialize;
use serde_json::{Value, json};
use voicegate_common::{AuditRef, RedactionConfig};

use super::{Part, RedactError, RedactedSegment, Redaction, Redactor, Segment};

/// Regulus has no phase for stored records yet (esploro-group/regulus#411). Of the phases
/// it has, this one only redacts. It is sent without a `target`, which would be a model id.
const PHASE: &str = "model_output";

/// Connection to a regulus control plane inside the firm's deployment
#[derive(Clone)]
pub struct Regulus {
    pub(super) url: reqwest::Url,
    token: Option<String>,
    client: reqwest::Client,
}

impl Regulus {
    /// Connect to the configured server, or return `None` when redaction is off.
    pub fn new(config: &RedactionConfig, token: Option<String>) -> anyhow::Result<Option<Self>> {
        let Some(url) = &config.regulus_url else {
            return Ok(None);
        };
        ensure!(
            config.timeout_ms > 0,
            "redaction timeout_ms must be positive"
        );
        let url = reqwest::Url::parse(&format!("{}/v1/check", url.trim_end_matches('/')))?;
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "invalid regulus URL"
        );
        Ok(Some(Self {
            url,
            token: token.filter(|t| !t.is_empty()),
            client: reqwest::Client::builder()
                .timeout(Duration::from_millis(config.timeout_ms))
                .redirect(reqwest::redirect::Policy::none())
                // Transcripts go straight to the firm's server, not through an egress proxy.
                .no_proxy()
                .build()?,
        }))
    }

    /// A redactor whose requests carry the job and tenant for regulus's audit trail.
    pub fn for_job(&self, tenant_id: &str, job_id: &str) -> RegulusClient<'_> {
        RegulusClient {
            regulus: self,
            context: json!({
                "app_name": "voicegate",
                "agent_name": "voicegate-worker",
                "session_id": job_id,
                "invocation_id": uuid::Uuid::new_v4(),
                "tenant_id": tenant_id,
            }),
        }
    }
}

/// [`Redactor`] for one job, backed by regulus
pub struct RegulusClient<'a> {
    regulus: &'a Regulus,
    context: Value,
}

impl Redactor for RegulusClient<'_> {
    async fn redact(&self, segments: &[Segment]) -> Result<Redaction, RedactError> {
        let texts: Vec<&str> = segments.iter().map(|s| s.text.as_str()).collect();
        let mut request = self
            .regulus
            .client
            .post(self.regulus.url.clone())
            .json(&json!({"phase": PHASE, "context": self.context, "texts": texts}));
        if let Some(token) = &self.regulus.token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.map_err(transport_error)?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(RedactError::Status(response.status().as_u16()));
        }
        let body = response.bytes().await.map_err(transport_error)?;
        serde_json::from_slice::<CheckResponse>(&body)
            .map_err(|_| RedactError::InvalidResponse)?
            .into_redaction()
    }
}

fn transport_error(error: reqwest::Error) -> RedactError {
    if error.is_timeout() {
        RedactError::Timeout
    } else {
        RedactError::Unreachable
    }
}

/// The parts of regulus's `CheckResponse` that redaction needs
#[derive(Deserialize)]
pub(super) struct CheckResponse {
    pub decision: String,
    pub texts: Vec<String>,
    /// Number of matches by pattern name, over all texts
    pub redactions: BTreeMap<String, usize>,
    /// Absent if nothing matched, unless regulus also records what it allows
    pub audit: Option<AuditRef>,
}

impl CheckResponse {
    /// Regulus replaces a match with `<PATTERN_n>`, where `n` numbers the distinct values.
    pub fn into_redaction(self) -> Result<Redaction, RedactError> {
        if self.decision != "allow" {
            return Err(RedactError::NotAllowed);
        }
        let mut found = BTreeMap::new();
        let segments = self
            .texts
            .iter()
            .map(|text| RedactedSegment {
                parts: self.parts(text, &mut found),
            })
            .collect();
        // Every reported match must be accounted for, or a token would pass as spoken text.
        if found != self.redactions {
            return Err(RedactError::InvalidResponse);
        }
        Ok(Redaction {
            segments,
            redactions: self.redactions,
            audit: self.audit,
        })
    }

    fn parts(&self, text: &str, found: &mut BTreeMap<String, usize>) -> Vec<Part> {
        let mut parts = Vec::new();
        let (mut kept, mut at) = (0, 0);
        while let Some(offset) = text[at..].find('<') {
            let start = at + offset;
            at = start + 1;
            if let Some((pattern, len)) = self.token(&text[start..]) {
                parts.push(Part::Kept(text[kept..start].to_string()));
                parts.push(Part::Redacted {
                    pattern: pattern.to_string(),
                });
                *found.entry(pattern.to_string()).or_default() += 1;
                at = start + len;
                kept = at;
            }
        }
        parts.push(Part::Kept(text[kept..].to_string()));
        parts
    }

    /// The pattern name and length of the token that `text` starts with
    fn token(&self, text: &str) -> Option<(&str, usize)> {
        let len = text.find('>')? + 1;
        let (name, number) = text[1..len - 1].rsplit_once('_')?;
        let (name, _) = self.redactions.get_key_value(name)?;
        let numbered = !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit());
        numbered.then_some((name.as_str(), len))
    }
}
