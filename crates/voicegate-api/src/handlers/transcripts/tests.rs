//! Read the transcript, caption and NLP routes with disposable loopback services.
use std::sync::Arc;

use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use serde_json::{Value, json};
use voicegate_common::{ControlPlaneClient, RedactionStatus};

use crate::closegate::tests::{idle_queue, serve};
use crate::{routes, state::AppState};

const ORIGINAL: &str = "4111";
const REDACTED: &str = "[REDACTED:CARD_NUMBER]";

fn transcript(value: &str) -> Value {
    json!({"monologues": [{"speaker": 0, "elements": [
        {"type": "text", "value": value, "ts": 0.0, "end_ts": 1.0},
    ]}]})
}

/// Serve one transcribed job. The redacted object exists only when redaction completed.
async fn api(job_redaction: Option<RedactionStatus>, redaction_enabled: bool) -> String {
    let metadata = json!({
        "job": {
            "id": "j1", "status": "transcribed", "type": "async",
            "created_on": "2027-01-01T00:00:00Z", "duration_seconds": 1.0,
            "redaction": job_redaction, "redaction_detail": "regulus timed out",
        },
        "tenant_id": "desk",
        "priority": "standard",
        "config": {
            "skip_diarization": false, "skip_punctuation": false,
            "remove_disfluencies": false, "filter_profanity": false,
        },
        "s3_nlp_key": "jobs/j1/nlp.json",
    });
    let mut store = Router::new()
        .route(
            "/internal/auth/validate",
            post(|| async { Json(json!({"valid": true, "tenant_id": "desk", "key_id": "k"})) }),
        )
        .route(
            "/bucket/jobs/j1/metadata.json",
            get(move || async move { Json(metadata) }),
        )
        .route(
            "/bucket/jobs/j1/transcript.json",
            get(|| async { Json(transcript(ORIGINAL)) }),
        )
        .route(
            "/bucket/jobs/j1/nlp.json",
            get(|| async { Json(json!({"job_id": "j1"})) }),
        );
    if job_redaction == Some(RedactionStatus::Completed) {
        store = store.route(
            "/bucket/jobs/j1/transcript.redacted.json",
            get(|| async { Json(transcript(REDACTED)) }),
        );
    }
    let base = serve(store).await;

    let s3 = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .credentials_provider(Credentials::new("test", "test", None, None, "fixture"))
        .region(Region::new("us-east-1"))
        .force_path_style(true)
        .endpoint_url(&base)
        .build();
    let mut config = voicegate_common::AppConfig::default();
    config.storage.bucket = "bucket".into();
    config.redaction.regulus_url = redaction_enabled.then(|| "http://regulus.invalid".into());
    let state = AppState {
        config,
        s3: aws_sdk_s3::Client::from_conf(s3),
        redis: idle_queue().await,
        cache: Arc::new(sled::Config::new().temporary(true).open().unwrap()),
        control: ControlPlaneClient::new(&base, "test"),
        closegate: None,
    };
    let routes = Router::new()
        .merge(routes::transcripts::router())
        .merge(routes::nlp::router());
    serve(routes.with_state(Arc::new(state))).await
}

async fn read(base: &str, path: &str, accept: &str) -> (StatusCode, String) {
    let response = reqwest::Client::new()
        .get(format!("{base}/jobs/j1/{path}"))
        .bearer_auth("voicegate_test")
        .header("Accept", accept)
        .send()
        .await
        .unwrap();
    (response.status(), response.text().await.unwrap())
}

#[tokio::test]
async fn redaction_off_serves_the_original() {
    let base = api(None, false).await;
    for path in ["transcript", "transcript?version=original"] {
        let (status, body) = read(&base, path, "application/json").await;
        assert_eq!(status, 200, "{path}");
        let body: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["source"]["version"], "original");
        assert_eq!(body["monologues"][0]["elements"][0]["value"], ORIGINAL);
    }
    let (status, _) = read(&base, "transcript?version=redacted", "text/plain").await;
    assert_eq!(status, 409);
    let (status, body) = read(&base, "transcript?version=raw", "text/plain").await;
    assert_eq!(status, 400);
    assert!(body.contains("original or redacted"), "{body}");
    assert_eq!(read(&base, "nlp", "application/json").await.0, 200);
}

#[tokio::test]
async fn redaction_completed_serves_the_redacted_version() {
    // The job's own state counts even if redaction was turned off since.
    for enabled in [true, false] {
        let base = api(Some(RedactionStatus::Completed), enabled).await;
        for path in ["transcript", "transcript?version=redacted"] {
            let (status, body) = read(&base, path, "application/json").await;
            assert_eq!(status, 200, "{path}");
            let body: Value = serde_json::from_str(&body).unwrap();
            assert_eq!(body["source"]["version"], "redacted");
            assert_eq!(body["monologues"][0]["elements"][0]["value"], REDACTED);
        }
        for (path, accept) in [
            ("transcript", "text/plain"),
            ("captions", "application/x-subrip"),
            ("captions", "text/vtt"),
        ] {
            let (status, body) = read(&base, path, accept).await;
            assert_eq!(status, 200, "{path} {accept}");
            assert!(body.contains(REDACTED) && !body.contains(ORIGINAL));
        }
        let (status, body) = read(&base, "transcript?version=original", "text/plain").await;
        assert_eq!(status, 403);
        assert!(!body.contains(ORIGINAL));
        assert_eq!(read(&base, "nlp", "application/json").await.0, 200);
    }
}

#[tokio::test]
async fn missing_redaction_never_falls_back_to_the_original() {
    for (redaction, enabled, reason) in [
        (Some(RedactionStatus::Pending), true, "regulus timed out"),
        (Some(RedactionStatus::Pending), false, "regulus timed out"),
        (Some(RedactionStatus::Failed), true, "regulus timed out"),
        (Some(RedactionStatus::Failed), false, "regulus timed out"),
        (None, true, "redaction was off in the worker"),
    ] {
        let base = api(redaction, enabled).await;
        for (path, expected) in [
            ("transcript", 409),
            ("transcript?version=redacted", 409),
            ("transcript?version=original", 403),
            ("captions", 409),
            ("nlp", 409),
        ] {
            let (status, body) = read(&base, path, "text/plain").await;
            assert_eq!(status, expected, "{path} {redaction:?}");
            assert!(!body.contains(ORIGINAL), "{path} {redaction:?}");
            if expected == 409 {
                assert!(body.contains(reason), "{body}");
            }
        }
    }
}
