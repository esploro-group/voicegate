//! Tests for the client against a stub server.
//!
//! Each test starts an axum server on `127.0.0.1:0`, points a
//! [`VoicegateClient`] at it and checks both what the client sent and what it
//! made of the reply. Nothing leaves the loopback interface.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use serde_json::json;
use voicegate_client::{ClientError, TranscribeOptions, VoicegateClient};
use voicegate_common::{Account, AccountUsage, Job, JobStatus, JobType, ModelUsage, Transcript};

/// One canned reply the stub server sends.
#[derive(Clone, Debug)]
struct Reply {
    status: StatusCode,
    content_type: Option<String>,
    body: Vec<u8>,
}

impl Reply {
    /// A 200 with a JSON body
    fn json(value: serde_json::Value) -> Self {
        Self {
            status: StatusCode::OK,
            content_type: Some("application/json".to_string()),
            body: serde_json::to_vec(&value).expect("serialise stub body"),
        }
    }

    /// A reply with the given status and a JSON body
    fn json_status(status: StatusCode, value: serde_json::Value) -> Self {
        Self {
            status,
            ..Self::json(value)
        }
    }

    /// A reply with the given status and no body
    fn status(status: StatusCode) -> Self {
        Self {
            status,
            content_type: None,
            body: Vec::new(),
        }
    }
}

/// One request the stub server received.
#[derive(Clone, Debug, Default)]
struct Recorded {
    method: String,
    path: String,
    query: String,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

/// A stub server that records requests and answers from a queue of replies.
#[derive(Clone)]
struct Stub {
    endpoint: String,
    seen: Arc<Mutex<Vec<Recorded>>>,
    replies: Arc<Mutex<VecDeque<Reply>>>,
}

impl Stub {
    /// Start the stub; the last reply is repeated once the queue is down to one.
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub server");
        let endpoint = format!(
            "http://{}",
            listener.local_addr().expect("stub server address")
        );

        let stub = Self {
            endpoint,
            seen: Arc::default(),
            replies: Arc::new(Mutex::new(replies.into())),
        };

        let app = Router::new().fallback(respond).with_state(stub.clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("run stub server");
        });

        stub
    }

    fn client(&self) -> VoicegateClient {
        VoicegateClient::new(&self.endpoint, "test-key")
    }

    fn requests(&self) -> Vec<Recorded> {
        self.seen.lock().expect("stub request log").clone()
    }

    fn only_request(&self) -> Recorded {
        let requests = self.requests();
        assert_eq!(
            requests.len(),
            1,
            "expected exactly one request, got {}",
            requests.len()
        );
        requests.into_iter().next().expect("one request")
    }
}

/// Record the request, then answer with the next queued reply.
async fn respond(State(stub): State<Stub>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, 8 * 1024 * 1024).await.unwrap_or_default();

    stub.seen.lock().expect("stub request log").push(Recorded {
        method: parts.method.to_string(),
        path: parts.uri.path().to_string(),
        query: parts.uri.query().unwrap_or_default().to_string(),
        headers: parts.headers,
        body: bytes.to_vec(),
    });

    let reply = {
        let mut queue = stub.replies.lock().expect("stub reply queue");
        if queue.len() > 1 {
            queue.pop_front()
        } else {
            queue.front().cloned()
        }
        .unwrap_or_else(|| Reply::status(StatusCode::INTERNAL_SERVER_ERROR))
    };

    let mut response = Response::new(Body::from(reply.body));
    *response.status_mut() = reply.status;
    if let Some(content_type) = reply.content_type {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            content_type.parse().expect("content type header"),
        );
    }
    response
}

/// A job the stub can hand back.
fn job(id: &str, status: JobStatus) -> Job {
    let mut job = Job::new(JobType::Async, Some("en".to_string()));
    job.id = id.to_string();
    job.status = status;
    job
}

#[tokio::test]
async fn submit_url_sends_the_options_as_json() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_1",
        JobStatus::InProgress
    )))])
    .await;

    let options = TranscribeOptions {
        language: Some("en".to_string()),
        speakers_count: Some(2),
        skip_diarization: true,
        skip_punctuation: true,
        remove_disfluencies: true,
        filter_profanity: true,
        vocabulary_id: Some("vocab_1".to_string()),
        priority: Some("high".to_string()),
        callback_url: Some("https://desk.internal/hook".to_string()),
    };
    let submitted = stub
        .client()
        .submit_url("https://files.internal/call.wav", options)
        .await
        .expect("submit_url");

    assert_eq!(submitted.id, "job_1");
    assert_eq!(submitted.status, JobStatus::InProgress);

    let request = stub.only_request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/speechtotext/v1/jobs");
    assert_eq!(request.header("authorization"), "Bearer test-key");
    assert_eq!(request.header("content-type"), "application/json");

    let body = request.json();
    assert_eq!(body["media_url"], "https://files.internal/call.wav");
    assert_eq!(body["language"], "en");
    assert_eq!(body["speakers_count"], 2);
    assert_eq!(body["skip_diarization"], true);
    assert_eq!(body["skip_punctuation"], true);
    assert_eq!(body["remove_disfluencies"], true);
    assert_eq!(body["filter_profanity"], true);
    assert_eq!(body["custom_vocabulary_id"], "vocab_1");
    assert_eq!(body["priority"], "high");
    assert_eq!(body["callback_url"], "https://desk.internal/hook");
}

#[tokio::test]
async fn submit_url_leaves_unset_options_out_of_the_body() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_1",
        JobStatus::InProgress
    )))])
    .await;

    stub.client()
        .submit_url(
            "https://files.internal/call.wav",
            TranscribeOptions::default(),
        )
        .await
        .expect("submit_url");

    let body = stub.only_request().json();
    assert_eq!(body["media_url"], "https://files.internal/call.wav");
    assert_eq!(
        body.as_object().expect("JSON object").len(),
        1,
        "only media_url should be sent: {body}"
    );
}

#[tokio::test]
async fn submit_file_posts_the_file_as_multipart() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_2",
        JobStatus::InProgress
    )))])
    .await;

    let path =
        std::env::temp_dir().join(format!("voicegate-client-test-{}.wav", std::process::id()));
    std::fs::write(&path, b"RIFF....WAVEfmt ").expect("write test audio");

    let options = TranscribeOptions {
        language: Some("en".to_string()),
        speakers_count: Some(2),
        skip_diarization: false,
        skip_punctuation: false,
        remove_disfluencies: false,
        filter_profanity: false,
        vocabulary_id: Some("vocab_1".to_string()),
        priority: Some("standard".to_string()),
        callback_url: None,
    };
    let submitted = stub
        .client()
        .submit_file(&path, options)
        .await
        .expect("submit_file");
    std::fs::remove_file(&path).expect("remove test audio");

    assert_eq!(submitted.id, "job_2");

    let request = stub.only_request();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/speechtotext/v1/jobs");
    assert_eq!(request.header("authorization"), "Bearer test-key");
    assert!(
        request
            .header("content-type")
            .starts_with("multipart/form-data"),
        "content type was {}",
        request.header("content-type")
    );

    let body = request.text();
    assert!(body.contains("name=\"media\""), "no media part: {body}");
    assert!(
        body.contains("filename=\"voicegate-client-test-"),
        "no filename: {body}"
    );
    assert!(body.contains("audio/wav"), "no part content type: {body}");
    assert!(
        body.contains("name=\"language\""),
        "no language part: {body}"
    );
    assert!(
        body.contains("name=\"speakers_count\""),
        "no speakers part: {body}"
    );
    assert!(
        body.contains("name=\"custom_vocabulary_id\""),
        "no vocabulary part: {body}"
    );
    assert!(
        body.contains("name=\"priority\""),
        "no priority part: {body}"
    );
    assert!(
        !body.contains("name=\"callback_url\""),
        "callback_url should not be sent when unset: {body}"
    );
}

#[tokio::test]
async fn submit_file_streams_the_complete_multi_chunk_payload() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_streamed",
        JobStatus::InProgress
    )))])
    .await;

    let path = std::env::temp_dir().join(format!(
        "voicegate-client-stream-test-{}.wav",
        std::process::id()
    ));
    let payload: Vec<u8> = (0..256 * 1024 + 23)
        .map(|index| ((index + index / 256) % 251) as u8)
        .collect();
    std::fs::write(&path, &payload).expect("write synthetic test payload");

    let result = stub
        .client()
        .submit_file(&path, TranscribeOptions::default())
        .await;
    std::fs::remove_file(&path).expect("remove test payload");
    assert_eq!(result.expect("submit file").id, "job_streamed");

    let request = stub.only_request();
    let boundary = request
        .header("content-type")
        .strip_prefix("multipart/form-data; boundary=")
        .expect("multipart boundary");
    let header_end = request
        .body
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .expect("end of media headers");
    let closing = format!("\r\n--{boundary}--\r\n");
    let received = request.body[header_end + 4..]
        .strip_suffix(closing.as_bytes())
        .expect("closing multipart boundary");
    assert_eq!(received.len(), payload.len());
    assert!(
        received == payload,
        "multipart media bytes differ from the file"
    );
    assert_eq!(
        request.header("content-length"),
        request.body.len().to_string()
    );
}

#[tokio::test]
async fn get_job_requests_one_job() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_3",
        JobStatus::Transcribed,
    )))])
    .await;

    let fetched = stub.client().get_job("job_3").await.expect("get_job");

    assert_eq!(fetched.id, "job_3");
    assert_eq!(fetched.status, JobStatus::Transcribed);

    let request = stub.only_request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/speechtotext/v1/jobs/job_3");
    assert_eq!(request.header("authorization"), "Bearer test-key");
}

#[tokio::test]
async fn list_jobs_passes_the_page_size_and_cursor() {
    let stub = Stub::start(vec![Reply::json(json!([job(
        "job_4",
        JobStatus::Transcribed
    )]))])
    .await;

    let jobs = stub
        .client()
        .list_jobs(10, Some("job_prev"))
        .await
        .expect("list_jobs");

    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, "job_4");

    let request = stub.only_request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/speechtotext/v1/jobs");
    assert_eq!(request.query, "limit=10&starting_after=job_prev");
}

#[tokio::test]
async fn list_jobs_without_a_cursor_sends_only_the_page_size() {
    let stub = Stub::start(vec![Reply::json(json!([]))]).await;

    let jobs = stub.client().list_jobs(25, None).await.expect("list_jobs");

    assert!(jobs.is_empty());
    assert_eq!(stub.only_request().query, "limit=25");
}

#[tokio::test]
async fn delete_job_accepts_an_empty_204() {
    let stub = Stub::start(vec![Reply::status(StatusCode::NO_CONTENT)]).await;

    stub.client().delete_job("job_5").await.expect("delete_job");

    let request = stub.only_request();
    assert_eq!(request.method, "DELETE");
    assert_eq!(request.path, "/speechtotext/v1/jobs/job_5");
    assert_eq!(request.header("authorization"), "Bearer test-key");
}

#[tokio::test]
async fn delete_job_surfaces_a_gate_refusal_body() {
    // A closegate refusal is a 403 carrying the reason and the rule text; the
    // client hands the body to the caller so it can show why deletion stopped.
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::FORBIDDEN,
        json!({
            "reason": "retention period has not elapsed",
            "rule_text": "MiFID II Art 16(7)"
        }),
    )])
    .await;

    let error = stub
        .client()
        .delete_job("job_6")
        .await
        .expect_err("a refused delete is an error");

    assert_eq!(
        error.to_string(),
        r#"API error: HTTP 403 Forbidden: {"reason":"retention period has not elapsed","rule_text":"MiFID II Art 16(7)"}"#
    );
    assert!(
        matches!(error, ClientError::Refused { ref reason, ref clause }
            if reason == "retention period has not elapsed" && clause == "MiFID II Art 16(7)"),
        "got {error:?}"
    );
}

#[tokio::test]
async fn json_endpoint_surfaces_typed_gate_refusal() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::FORBIDDEN,
        json!({"reason": "policy denied", "rule_text": "example rule"}),
    )])
    .await;
    let error = stub.client().get_job("job_6").await.expect_err("refused");
    assert!(
        matches!(error, ClientError::Refused { ref reason, ref clause }
            if reason == "policy denied" && clause == "example rule"),
        "got {error:?}"
    );
}

#[tokio::test]
async fn malformed_or_unrelated_forbidden_keeps_http_status() {
    for body in [
        b"".as_slice(),
        b"not JSON",
        br#"{"error":"forbidden"}"#,
        br#"{"reason":"denied"}"#,
        br#"{"rule_text":"example rule"}"#,
        br#"{"reason":"denied","rule_text":null}"#,
        br#"{"reason":123,"rule_text":"example rule"}"#,
        b"{\"reason\":\"\xff\",\"rule_text\":\"example rule\"}",
    ] {
        let stub = Stub::start(vec![Reply {
            status: StatusCode::FORBIDDEN,
            content_type: Some("application/json".to_string()),
            body: body.to_vec(),
        }])
        .await;

        let error = stub.client().delete_job("job_6").await.expect_err("403");
        assert!(
            matches!(error, ClientError::Http(StatusCode::FORBIDDEN)),
            "got {error:?} for {body:?}"
        );
        let error = stub.client().get_job("job_6").await.expect_err("403");
        assert!(
            matches!(error, ClientError::Http(StatusCode::FORBIDDEN)),
            "got {error:?} for {body:?}"
        );
    }
}

#[tokio::test]
async fn delete_job_maps_known_error_statuses() {
    for status in [
        StatusCode::BAD_REQUEST,
        StatusCode::UNAUTHORIZED,
        StatusCode::NOT_FOUND,
        StatusCode::TOO_MANY_REQUESTS,
    ] {
        let stub = Stub::start(vec![Reply::json_status(
            status,
            json!({"message": "example"}),
        )])
        .await;
        let error = stub
            .client()
            .delete_job("job_6")
            .await
            .expect_err("error status");
        assert!(
            match (status, &error) {
                (StatusCode::BAD_REQUEST, ClientError::BadRequest(body))
                | (StatusCode::NOT_FOUND, ClientError::NotFound(body)) => body.contains("example"),
                (StatusCode::UNAUTHORIZED, ClientError::Unauthorized(_))
                | (StatusCode::TOO_MANY_REQUESTS, ClientError::RateLimited) => true,
                _ => false,
            },
            "got {error:?} for {status}"
        );
    }
}

#[tokio::test]
async fn get_transcript_asks_for_the_rev_transcript_shape() {
    let stub = Stub::start(vec![Reply::json(json!({
        "monologues": [],
        "detected_language": "en"
    }))])
    .await;

    let transcript = stub
        .client()
        .get_transcript("job_7")
        .await
        .expect("get_transcript");

    assert_eq!(transcript.detected_language.as_deref(), Some("en"));
    assert!(transcript.monologues.is_empty());

    let request = stub.only_request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/speechtotext/v1/jobs/job_7/transcript");
    assert_eq!(
        request.header("accept"),
        "application/vnd.rev.transcript.v1.0+json"
    );
}

#[tokio::test]
async fn get_account_requests_account_usage() {
    let account = Account {
        email: "desk@example.com".to_string(),
        usage: AccountUsage::from_models(vec![ModelUsage {
            engine: "tinyasr".to_string(),
            model_id: "en-ru-uk".to_string(),
            model_revision: Some("abc123".to_string()),
            duration_seconds: 5400.0,
            job_count: 3,
        }]),
    };
    let stub = Stub::start(vec![Reply::json(
        serde_json::to_value(&account).expect("serialise account"),
    )])
    .await;

    let fetched = stub.client().get_account().await.expect("get_account");

    assert_eq!(fetched.email, "desk@example.com");
    assert_eq!(fetched.usage.total_duration_seconds, 5400.0);
    assert_eq!(fetched.usage.job_count, 3);
    assert_eq!(fetched.usage.by_model.len(), 1);

    let request = stub.only_request();
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/speechtotext/v1/account");
    assert_eq!(request.header("authorization"), "Bearer test-key");
}

#[tokio::test]
async fn wait_for_job_polls_until_the_job_is_transcribed() {
    let stub = Stub::start(vec![
        Reply::json(json!(job("job_8", JobStatus::InProgress))),
        Reply::json(json!(job("job_8", JobStatus::Transcribed))),
    ])
    .await;

    let finished = stub
        .client()
        .wait_for_job("job_8", 0, 60)
        .await
        .expect("wait_for_job");

    assert_eq!(finished.status, JobStatus::Transcribed);
    assert_eq!(
        stub.requests().len(),
        2,
        "expected one poll after the first"
    );
}

#[tokio::test]
async fn wait_for_job_stops_when_the_job_fails() {
    let stub = Stub::start(vec![Reply::json(json!(job("job_9", JobStatus::Failed)))]).await;

    let finished = stub
        .client()
        .wait_for_job("job_9", 0, 60)
        .await
        .expect("a failed job is still a finished job");

    assert_eq!(finished.status, JobStatus::Failed);
    assert_eq!(stub.requests().len(), 1);
}

#[tokio::test]
async fn wait_for_job_times_out_while_the_job_is_in_progress() {
    let stub = Stub::start(vec![Reply::json(json!(job(
        "job_10",
        JobStatus::InProgress,
    )))])
    .await;

    let error = stub
        .client()
        .wait_for_job("job_10", 0, 0)
        .await
        .expect_err("a job that never finishes times out");

    assert!(matches!(error, ClientError::Timeout), "got {error:?}");
}

#[tokio::test]
async fn unauthorized_maps_401() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::UNAUTHORIZED,
        json!({"error": "unauthorized", "message": "Invalid or missing API key"}),
    )])
    .await;

    let error = stub
        .client()
        .get_job("job_11")
        .await
        .expect_err("401 is an error");

    assert!(
        matches!(error, ClientError::Unauthorized(_)),
        "got {error:?}"
    );
}

#[tokio::test]
async fn not_found_maps_404() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::NOT_FOUND,
        json!({"error": "not_found", "message": "Job job_12 not found"}),
    )])
    .await;

    let error = stub
        .client()
        .get_job("job_12")
        .await
        .expect_err("404 is an error");

    match error {
        ClientError::NotFound(body) => {
            assert!(body.contains("Job job_12 not found"), "body was {body}")
        }
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[tokio::test]
async fn bad_request_maps_400() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_request", "message": "media_url is required"}),
    )])
    .await;

    let error = stub
        .client()
        .submit_url("", TranscribeOptions::default())
        .await
        .expect_err("400 is an error");

    assert!(matches!(error, ClientError::BadRequest(_)), "got {error:?}");
}

#[tokio::test]
async fn rate_limited_maps_429() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::TOO_MANY_REQUESTS,
        json!({"error": "rate_limited", "message": "Too many requests"}),
    )])
    .await;

    let error = stub
        .client()
        .get_account()
        .await
        .expect_err("429 is an error");

    assert!(matches!(error, ClientError::RateLimited), "got {error:?}");
}

#[tokio::test]
async fn an_unmapped_status_is_a_typed_http_error() {
    let stub = Stub::start(vec![Reply::json_status(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal_error", "message": "storage unavailable"}),
    )])
    .await;

    let error = stub
        .client()
        .get_account()
        .await
        .expect_err("500 is an error");

    assert!(matches!(
        error,
        ClientError::Http(StatusCode::INTERNAL_SERVER_ERROR)
    ));
    assert_eq!(
        error.to_string(),
        "API error: HTTP 500 Internal Server Error"
    );

    let error = stub.client().delete_job("job_6").await.expect_err("500");
    assert!(matches!(
        error,
        ClientError::Http(StatusCode::INTERNAL_SERVER_ERROR)
    ));
}

/// The transcript model the client hands back is the shared one.
#[tokio::test]
async fn get_transcript_returns_the_shared_transcript_model() {
    let stub = Stub::start(vec![Reply::json(json!({"monologues": []}))]).await;

    let transcript: Transcript = stub
        .client()
        .get_transcript("job_13")
        .await
        .expect("get_transcript");

    assert_eq!(transcript.to_plain_text(), "");
}
