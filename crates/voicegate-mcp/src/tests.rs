use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::*;
use axum::{
    Router,
    extract::{Request, State},
    response::{IntoResponse, Response},
    routing::get,
};
use rmcp::{RoleClient, model::CallToolRequestParams, service::RunningService};

#[derive(Clone, Default)]
struct StubState {
    transcript_requests: Arc<AtomicUsize>,
}

fn transcript_payload(text: &str, source: Value) -> Value {
    json!({
        "monologues": [{
            "speaker": 0,
            "elements": [{"type": "text", "value": text}]
        }],
        "source": source
    })
}

async fn stub(State(state): State<StubState>, request: Request) -> Response {
    if request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        != Some("Bearer synthetic")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let job = json!({"id":"job_2", "status":"transcribed", "language":"en",
        "created_on":"2026-01-02T00:00:00Z", "duration_seconds":42, "metadata":"omit from list"});
    match request.uri().path() {
        "/jobs" => axum::Json(json!([
            {"id":"job_1","status":"queued","created_on":"2026-01-01T00:00:00Z"},
            job, {"id":"job_3","status":"queued","created_on":"2026-01-03T00:00:00Z"}
        ]))
        .into_response(),
        "/jobs/job_2" => axum::Json(job).into_response(),
        path if path.ends_with("/transcript") => {
            state.transcript_requests.fetch_add(1, Ordering::SeqCst);
            if request
                .headers()
                .get(header::ACCEPT)
                .and_then(|v| v.to_str().ok())
                != Some("application/json")
            {
                return StatusCode::NOT_ACCEPTABLE.into_response();
            }
            match path {
                "/jobs/job_2/transcript" => axum::Json(transcript_payload(
                    "Synthetic call",
                    json!({"version": "original"}),
                ))
                .into_response(),
                "/jobs/job_redacted/transcript" => axum::Json(transcript_payload(
                    "Redacted call",
                    json!({"version": "redacted"}),
                ))
                .into_response(),
                "/jobs/job_query_redacted/transcript" => {
                    if request.uri().query() != Some("version=redacted") {
                        return (
                            StatusCode::BAD_REQUEST,
                            axum::Json(
                                json!({"error":"bad_request","message":"missing version=redacted"}),
                            ),
                        )
                            .into_response();
                    }
                    axum::Json(transcript_payload(
                        "Explicit redacted call",
                        json!({"version": "redacted"}),
                    ))
                    .into_response()
                }
                "/jobs/job_missing_version/transcript" => {
                    axum::Json(transcript_payload("Synthetic secret text", json!({})))
                        .into_response()
                }
                "/jobs/job_unknown_version/transcript" => axum::Json(transcript_payload(
                    "Synthetic secret text",
                    json!({"version": "masked"}),
                ))
                .into_response(),
                "/jobs/job_pending_409/transcript" => (
                    StatusCode::CONFLICT,
                    axum::Json(json!({
                        "error": "conflict",
                        "message": "Transcript redaction pending: queued",
                        "details": {"internal": "private-worker-path"}
                    })),
                )
                    .into_response(),
                "/jobs/job_raw_409/transcript" => {
                    (StatusCode::CONFLICT, "private upstream details").into_response()
                }
                _ => (StatusCode::NOT_FOUND, "private upstream details").into_response(),
            }
        }
        _ => (StatusCode::NOT_FOUND, "private upstream details").into_response(),
    }
}

struct Harness {
    client: RunningService<RoleClient, ()>,
    state: StubState,
    task: tokio::task::JoinHandle<std::result::Result<(), anyhow::Error>>,
    api: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn start() -> Result<Self> {
        let state = StubState::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let server = Voicegate::new(
            format!("http://{}", listener.local_addr()?).parse()?,
            "synthetic",
        )?;
        let app = Router::new().fallback(get(stub)).with_state(state.clone());
        let api = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (tx, rx) = tokio::io::duplex(65536);
        let task = tokio::spawn(async move {
            server.serve(tx).await.unwrap().waiting().await?;
            Ok(())
        });
        let client = ().serve(rx).await?;
        Ok(Self {
            client,
            state,
            task,
            api,
        })
    }

    async fn call(&self, name: &'static str, args: Value) -> CallToolResult {
        let request =
            CallToolRequestParams::new(name).with_arguments(args.as_object().unwrap().clone());
        self.client.call_tool(request).await.unwrap()
    }

    async fn stop(self) -> Result<()> {
        self.client.cancel().await?;
        self.task.await??;
        self.api.abort();
        Ok(())
    }
}

#[tokio::test]
async fn read_only_tools() -> Result<()> {
    let harness = Harness::start().await?;
    let tools = harness.client.list_all_tools().await?;
    let mut names = Vec::new();
    for tool in &tools {
        let hints = tool.annotations.as_ref().unwrap();
        assert_eq!(hints.read_only_hint, Some(true));
        assert_eq!(hints.destructive_hint, Some(false));
        names.push(tool.name.as_ref());
    }
    names.sort();
    assert_eq!(names, ["get_job", "get_transcript", "list_jobs"]);

    let jobs = harness
        .call(
            "list_jobs",
            json!({"limit":1,"since":"2026-01-02T00:00:00Z"}),
        )
        .await;
    let jobs = jobs.structured_content.unwrap();
    assert_eq!(jobs["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(jobs["jobs"][0]["id"], "job_2");
    assert!(jobs["jobs"][0].get("metadata").is_none());

    for id in ["missing", "../account"] {
        let error = harness.call("get_job", json!({"job_id":id})).await;
        assert_eq!(error.is_error, Some(true));
        assert!(!format!("{error:?}").contains("private upstream details"));
    }
    let job = harness.call("get_job", json!({"job_id":"job_2"})).await;
    assert_eq!(job.structured_content.unwrap()["duration_seconds"], 42);

    let expected_json = transcript_payload("Synthetic call", json!({"version": "original"}));
    for (format, expected) in [
        ("text", json!("Speaker 0: Synthetic call")),
        ("json", expected_json),
    ] {
        let result = harness
            .call("get_transcript", json!({"job_id":"job_2","format":format}))
            .await;
        assert_eq!(
            result.structured_content,
            Some(json!({"redacted":false,"transcript":expected}))
        );
    }

    harness.stop().await
}

#[tokio::test]
async fn get_transcript_labels_redacted_default_and_explicit() -> Result<()> {
    let harness = Harness::start().await?;

    let default_json = transcript_payload("Redacted call", json!({"version": "redacted"}));
    for (format, expected) in [
        ("text", json!("Speaker 0: Redacted call")),
        ("json", default_json),
    ] {
        let result = harness
            .call(
                "get_transcript",
                json!({"job_id":"job_redacted","format":format}),
            )
            .await;
        assert_eq!(
            result.structured_content,
            Some(json!({"redacted":true,"transcript":expected}))
        );
    }

    let explicit_json =
        transcript_payload("Explicit redacted call", json!({"version": "redacted"}));
    for (format, expected) in [
        ("text", json!("Speaker 0: Explicit redacted call")),
        ("json", explicit_json),
    ] {
        let result = harness
            .call(
                "get_transcript",
                json!({"job_id":"job_query_redacted","format":format,"version":"redacted"}),
            )
            .await;
        assert_eq!(
            result.structured_content,
            Some(json!({"redacted":true,"transcript":expected}))
        );
    }

    harness.stop().await
}

#[tokio::test]
async fn get_transcript_rejects_invalid_and_untrusted_versions() -> Result<()> {
    let harness = Harness::start().await?;

    let original_req = harness
        .call(
            "get_transcript",
            json!({"job_id":"job_2","format":"text","version":"original"}),
        )
        .await;
    assert_eq!(original_req.is_error, Some(true));
    assert_eq!(harness.state.transcript_requests.load(Ordering::SeqCst), 0);

    for job_id in ["job_missing_version", "job_unknown_version"] {
        for format in ["text", "json"] {
            let result = harness
                .call("get_transcript", json!({"job_id":job_id,"format":format}))
                .await;
            assert_eq!(result.is_error, Some(true));
            assert!(!format!("{result:?}").contains("Synthetic secret text"));
        }
    }

    harness.stop().await
}

#[tokio::test]
async fn get_transcript_handles_409_without_leaking_bodies() -> Result<()> {
    let harness = Harness::start().await?;

    let pending = harness
        .call(
            "get_transcript",
            json!({"job_id":"job_pending_409","format":"text"}),
        )
        .await;
    assert_eq!(pending.is_error, Some(true));
    let pending_debug = format!("{pending:?}");
    assert!(pending_debug.contains("Transcript redaction pending: queued"));
    assert!(!pending_debug.contains("private-worker-path"));

    let raw = harness
        .call(
            "get_transcript",
            json!({"job_id":"job_raw_409","format":"json"}),
        )
        .await;
    assert_eq!(raw.is_error, Some(true));
    let raw_debug = format!("{raw:?}");
    assert!(raw_debug.contains("HTTP 409"));
    assert!(!raw_debug.contains("private upstream details"));

    harness.stop().await
}
