//! Stand-in for regulus with its contract: `texts` in the same order and length, matches
//! replaced by `<PATTERN_n>`, and `redactions` counts by pattern.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use axum::{Json, Router, http::StatusCode, routing::post};
use serde_json::{Value, json};

use super::regulus::CheckResponse;
use super::{RedactError, Redaction, Redactor, Segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    ServerError,
    WrongLength,
    TimesOut,
}

pub fn audit() -> Value {
    json!({"chain_index": 7, "event_hash": "ab12", "prev_event_hash": "cd34"})
}

/// Replaces the given values wherever they appear.
#[derive(Clone)]
pub struct Stub {
    pub mode: Mode,
    pub private: Vec<(&'static str, &'static str)>,
}

impl Stub {
    pub fn new(mode: Mode, private: &[(&'static str, &'static str)]) -> Self {
        Self {
            mode,
            private: private.to_vec(),
        }
    }

    fn check(&self, texts: &[&str]) -> Value {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut numbers: HashMap<&str, usize> = HashMap::new();
        let mut redacted: Vec<String> = texts.iter().map(|t| t.to_string()).collect();
        for (value, pattern) in &self.private {
            let number = numbers.entry(pattern).or_default();
            *number += 1;
            for text in &mut redacted {
                let matches = text.matches(value).count();
                if matches > 0 {
                    *counts.entry(pattern).or_default() += matches;
                    *text = text.replace(value, &format!("<{pattern}_{number}>"));
                }
            }
        }
        if self.mode == Mode::WrongLength {
            redacted.pop();
        }
        // Without matches there is no audit event, and the field is left out.
        let mut answer = json!({"decision": "allow", "texts": redacted, "redactions": counts});
        if !counts.is_empty() {
            answer["audit"] = audit();
        }
        answer
    }

    /// Serve the stub at `/v1/check`, for testing the real client. Returns the base URL.
    pub async fn serve(self) -> String {
        let check = async move |Json(body): Json<Value>| {
            assert_eq!(body["phase"], "model_output");
            assert!(body.get("target").is_none());
            assert_eq!(body["context"]["app_name"], "voicegate");
            assert_eq!(body["context"]["session_id"], "job_1");
            assert_eq!(body["context"]["tenant_id"], "desk");
            match self.mode {
                Mode::ServerError => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({}))),
                Mode::TimesOut => tokio::time::sleep(Duration::from_secs(5)).await,
                Mode::Normal | Mode::WrongLength => {}
            }
            let texts: Vec<&str> = body["texts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap())
                .collect();
            (StatusCode::OK, Json(self.check(&texts)))
        };
        serve(Router::new().route("/v1/check", post(check))).await
    }
}

pub async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

impl Redactor for Stub {
    async fn redact(&self, segments: &[Segment]) -> Result<Redaction, RedactError> {
        match self.mode {
            Mode::ServerError => return Err(RedactError::Status(500)),
            Mode::TimesOut => return Err(RedactError::Timeout),
            Mode::Normal | Mode::WrongLength => {}
        }
        let texts: Vec<&str> = segments.iter().map(|s| s.text.as_str()).collect();
        serde_json::from_value::<CheckResponse>(self.check(&texts))
            .unwrap()
            .into_redaction()
    }
}
