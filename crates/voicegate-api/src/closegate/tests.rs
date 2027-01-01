//! Exercise the real delete route with disposable loopback services.
use super::*;
use crate::{routes, state::AppState};
use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use serde_json::Value;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use voicegate_common::{
    ControlPlaneClient, Job, JobConfig, JobMetadata, JobSubmitRequest, JobType,
};

pub(crate) async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

// AppState opens a Redis connection, but the routes under test never queue work.
pub(crate) async fn idle_queue() -> redis::aio::ConnectionManager {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client =
        redis::Client::open(format!("redis://{}", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 1024];
        while let Ok(n) = socket.read(&mut buf).await {
            if n == 0 {
                break;
            }
            for _ in 0..buf[..n].iter().filter(|&&b| b == b'*').count() {
                socket.write_all(b"+OK\r\n").await.unwrap();
            }
        }
    });
    redis::aio::ConnectionManager::new(client).await.unwrap()
}

#[derive(Default)]
struct Store {
    deleted: AtomicBool,
    audit: Mutex<Vec<Value>>,
    fail_audit: AtomicBool,
}

async fn api(gate: String, store: Arc<Store>) -> String {
    let request: JobSubmitRequest = serde_json::from_value(json!({})).unwrap();
    let mut job = Job::new(JobType::Async, None);
    job.id = "j1".into();
    job.status = voicegate_common::JobStatus::Transcribed;
    let metadata = JobMetadata {
        job,
        tenant_id: "desk".into(),
        priority: request.priority,
        config: JobConfig::from(&request),
        s3_audio_key: None,
        s3_transcript_key: None,
        s3_nlp_key: None,
        original_sha256: None,
        redaction_attempts: 0,
    };
    let mock = Router::new()
        .route("/internal/auth/validate",post(|| async {Json(json!({"valid":true,"tenant_id":"desk","key_id":"key_123"}))}))
        .route("/bucket/jobs/j1/metadata.json", get(move || async move {Json(metadata)}).delete(|State(s):State<Arc<Store>>| async move {
            s.deleted.store(true,Ordering::SeqCst);
            StatusCode::NO_CONTENT
        }))
        .route("/bucket/",get(|| async { "<ListBucketResult><Contents><Key>jobs/j1/metadata.json</Key></Contents></ListBucketResult>" }))
        .route("/bucket/audit/closegate/j1/{file}", put(|State(s):State<Arc<Store>>,Json(record):Json<Value>| async move {
            if s.fail_audit.load(Ordering::SeqCst) {return StatusCode::FORBIDDEN;}
            s.audit.lock().unwrap().push(record);
            StatusCode::OK
        })).with_state(store);
    let base = serve(mock).await;
    let storage = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .credentials_provider(Credentials::new("test", "test", None, None, "fixture"))
        .region(Region::new("us-east-1"))
        .force_path_style(true)
        .endpoint_url(&base)
        .build();
    let mut config = voicegate_common::AppConfig::default();
    config.storage.bucket = "bucket".into();
    let state = AppState {
        config,
        s3: aws_sdk_s3::Client::from_conf(storage),
        redis: idle_queue().await,
        cache: Arc::new(sled::Config::new().temporary(true).open().unwrap()),
        control: ControlPlaneClient::new(&base, "test"),
        closegate: Some(
            Gate::new(GateConfig {
                gate_url: gate,
                timeout_ms: 300,
            })
            .unwrap(),
        ),
    };
    serve(routes::jobs::router().with_state(Arc::new(state))).await
}

async fn delete(base: &str) -> reqwest::Response {
    reqwest::Client::new()
        .delete(format!("{base}/jobs/j1"))
        .bearer_auth("voicegate_test")
        .json(&json!({"reason":"expired","actor":"human:spoof"}))
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn closegate_denied_held_then_approved() {
    let answers = Arc::new(Mutex::new(vec![
        json!({"decision":"allow","audit_id":33}),
        json!({"decision":"requires_human_approval","request_id":"r1","audit_id":32}),
        json!({"decision":"deny","reason":"policy","rule_text":"retention","audit_id":31}),
    ]));
    let gate = serve(Router::new().route("/gate/tool-call",post(move |headers:HeaderMap,Json(body):Json<Value>| async move {
        assert_eq!(headers["X-Actor-Id"],"service:key_123");
        assert_eq!(body,json!({"tool_name":"voicegate.delete_job","harness":"voicegate","tool_input":{"job_id":"j1","tenant":"desk","reason":"expired"}}));
        Json(answers.lock().unwrap().pop().unwrap())
    }))).await;
    let store = Arc::new(Store::default());
    let base = api(gate, store.clone()).await;
    let deny = delete(&base).await;
    assert_eq!(deny.status(), 403);
    assert_eq!(
        deny.json::<Value>().await.unwrap(),
        json!({"reason":"policy","rule_text":"retention"})
    );
    assert!(!store.deleted.load(Ordering::SeqCst));
    let hold = delete(&base).await;
    assert_eq!(hold.status(), 202);
    assert_eq!(hold.json::<Value>().await.unwrap()["request_id"], "r1");
    assert!(!store.deleted.load(Ordering::SeqCst));
    assert_eq!(delete(&base).await.status(), 204);
    assert!(store.deleted.load(Ordering::SeqCst));
    let records = store.audit.lock().unwrap();
    assert_eq!(records.len(), 3);
    for (i, record) in records.iter().enumerate() {
        assert_eq!(record["closegate"]["audit_id"], 31 + i);
    }
}

#[tokio::test]
async fn closegate_refuses_failures() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let store = Arc::new(Store::default());
    let base = api(url, store.clone()).await;
    assert_eq!(delete(&base).await.status(), 503);
    assert!(!store.deleted.load(Ordering::SeqCst));
    for (status, body) in [
        (500, r#"{"decision":"allow","audit_id":42}"#),
        (200, "broken"),
        (200, r#"{"decision":"allow"}"#),
        (302, "{}"),
        (200, "timeout"),
        (200, r#"{"decision":"allow","audit_id":5}"#),
    ] {
        let gate = serve(Router::new().route(
            "/gate/tool-call",
            post(move || async move {
                if body == "timeout" {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                (StatusCode::from_u16(status).unwrap(), body)
            }),
        ))
        .await;
        let store = Arc::new(Store::default());
        store
            .fail_audit
            .store(status == 200 && body.contains("audit_id"), Ordering::SeqCst);
        let base = api(gate, store.clone()).await;
        assert_eq!(delete(&base).await.status(), 503, "{body}");
        assert!(!store.deleted.load(Ordering::SeqCst));
    }
}
