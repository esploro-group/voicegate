//! Run a job through the worker with stand-ins for the ASR engine, S3, Redis and regulus.

use std::collections::BTreeMap;
use std::sync::Mutex;

use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::IntoResponse;
use axum::{Json, Router, body::Bytes, routing::any};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use voicegate_common::{AsrProvenance, Monologue, RedactionConfig};

use super::*;
use crate::redaction::sha256;
use crate::redaction::stub::{Mode, Stub, audit, serve};

const METADATA: &str = "/bucket/jobs/job_1/metadata.json";
const ORIGINAL: &str = "/bucket/jobs/job_1/transcript.json";
const REDACTED: &str = "/bucket/jobs/job_1/transcript.redacted.json";
const NO_SUCH_KEY: &str = "<Error><Code>NoSuchKey</Code></Error>";
const PRECONDITION_FAILED: &str = "<Error><Code>PreconditionFailed</Code></Error>";
const NOT_IMPLEMENTED: &str = "<Error><Code>NotImplemented</Code></Error>";
const PRIVATE: &[(&str, &str)] = &[("1234", "ACCOUNT")];

struct Asr;

impl AsrEngine for Asr {
    fn name(&self) -> &'static str {
        "test"
    }

    fn transcribe(&self, _: &[f32], _: &str, _: &[String]) -> anyhow::Result<Transcript> {
        let mut monologue = Monologue::new(0);
        monologue.add_word("account", 0.0, 0.2, 0.9);
        monologue.add_punctuation(" ");
        monologue.add_word("1234", 0.3, 0.9, 0.9);
        let mut transcript = Transcript::new();
        transcript.monologues = vec![monologue];
        Ok(transcript)
    }

    fn model_info(&self) -> String {
        "test".to_string()
    }

    fn provenance(&self) -> AsrProvenance {
        serde_json::from_value(json!({
            "engine": "test", "engine_version": "1", "model_id": "test", "model_sha256": "00",
        }))
        .unwrap()
    }
}

/// Objects by path
type Objects = Arc<Mutex<BTreeMap<String, Bytes>>>;

/// 0.1 seconds of silence as 16 kHz mono WAV
fn wav() -> Vec<u8> {
    let data = [0; 3200];
    let mut wav = b"RIFF".to_vec();
    wav.extend((36 + data.len() as u32).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1, 0, 1, 0]); // PCM, one channel
    wav.extend(16_000u32.to_le_bytes());
    wav.extend(32_000u32.to_le_bytes());
    wav.extend([2, 0, 16, 0]); // bytes and bits per sample
    wav.extend(b"data");
    wav.extend((data.len() as u32).to_le_bytes());
    wav.extend(data);
    wav
}

fn objects() -> Objects {
    let metadata = json!({
        "job": {
            "id": "job_1", "status": "in_progress", "type": "async", "language": "en",
            "created_on": "2027-01-01T00:00:00Z",
        },
        "tenant_id": "desk",
        "priority": "standard",
        "config": {
            "skip_diarization": false, "skip_punctuation": false,
            "remove_disfluencies": false, "filter_profanity": false,
        },
        "s3_audio_key": "jobs/job_1/audio",
    });
    let objects = Objects::default();
    objects.lock().unwrap().extend([
        (METADATA.to_string(), metadata.to_string().into()),
        ("/bucket/jobs/job_1/audio".to_string(), wav().into()),
    ]);
    objects
}

/// Holds a write of the job's metadata until it is released
#[derive(Default)]
struct Hold {
    reached: Notify,
    released: Notify,
}

/// What the stand-in for S3 does with `If-Match` on a write
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IfMatch {
    /// Checks it, as S3 does
    Checked,
    /// Answers `NotImplemented`, as some S3-compatible stores do
    Unsupported,
}

/// The ETag the stand-in sends for an object
fn etag(body: &[u8]) -> String {
    format!("\"{}\"", sha256(body))
}

async fn bucket(objects: Objects, hold: Option<Arc<Hold>>, if_match: IfMatch) -> S3Client {
    let handle = async move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        let path = uri.path().to_string();
        if let Some(hold) = &hold
            && method == Method::PUT
            && path == METADATA
        {
            hold.reached.notify_one();
            hold.released.notified().await;
        }
        let mut objects = objects.lock().unwrap();
        let expected = headers.get(header::IF_MATCH).map(|v| v.to_str().unwrap());
        match (method, expected) {
            (Method::PUT, Some(_)) if if_match == IfMatch::Unsupported => {
                (StatusCode::NOT_IMPLEMENTED, NOT_IMPLEMENTED).into_response()
            }
            (Method::PUT, Some(expected)) => match objects.get(&path) {
                None => (StatusCode::NOT_FOUND, NO_SUCH_KEY).into_response(),
                Some(current) if etag(current) != expected => {
                    (StatusCode::PRECONDITION_FAILED, PRECONDITION_FAILED).into_response()
                }
                Some(_) => {
                    objects.insert(path, body);
                    StatusCode::OK.into_response()
                }
            },
            (Method::PUT, None) => {
                objects.insert(path, body);
                StatusCode::OK.into_response()
            }
            (Method::DELETE, _) => {
                objects.remove(&path);
                StatusCode::OK.into_response()
            }
            _ => match objects.get(&path) {
                Some(body) => ([(header::ETAG, etag(body))], body.clone()).into_response(),
                None => (StatusCode::NOT_FOUND, NO_SUCH_KEY).into_response(),
            },
        }
    };
    let config = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .credentials_provider(Credentials::new("test", "test", None, None, "fixture"))
        .region(Region::new("us-east-1"))
        .force_path_style(true)
        .endpoint_url(serve(Router::new().route("/{*key}", any(handle))).await)
        .build();
    S3Client::from_conf(config)
}

async fn idle_redis() -> String {
    redis("").await
}

/// Accepts every command and does nothing, but answers `command` with an error.
async fn redis(command: &'static str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("redis://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0; 1024];
        while let Ok(n @ 1..) = socket.read(&mut buf).await {
            let received = String::from_utf8_lossy(&buf[..n]);
            let answer = if !command.is_empty() && received.contains(command) {
                "-ERR refused\r\n"
            } else {
                "+OK\r\n"
            };
            for _ in buf[..n].iter().filter(|&&b| b == b'*') {
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        }
    });
    url
}

async fn regulus(mode: Mode) -> Option<Regulus> {
    connect(Stub::new(mode, PRIVATE).serve().await)
}

fn connect(url: String) -> Option<Regulus> {
    let config = RedactionConfig {
        regulus_url: Some(url),
        timeout_ms: 5_000,
    };
    Regulus::new(&config, None).unwrap()
}

async fn worker(redis_url: &str, regulus: Option<Regulus>) -> (Worker, Objects) {
    let objects = objects();
    let s3 = bucket(objects.clone(), None, IfMatch::Checked).await;
    let client = redis::Client::open(redis_url).unwrap();
    let redis = ConnectionManager::new(client).await.unwrap();
    let mut config = AppConfig::default();
    config.storage.bucket = "bucket".to_string();
    let worker = Worker {
        config,
        s3,
        conditional_writes: AtomicBool::new(true),
        redaction_retries: RetryQueue::new(
            redis.clone(),
            &format!("test:{}", uuid::Uuid::new_v4()),
        ),
        redis,
        cache: Arc::new(sled::Config::new().temporary(true).open().unwrap()),
        asr: Box::new(Asr),
        audio_processor: AudioProcessor::new(),
        #[cfg(feature = "nlp")]
        nlp: None,
        control: ControlPlaneClient::new("http://127.0.0.1:9", "test"),
        regulus,
        running: AtomicBool::new(true),
    };
    (worker, objects)
}

/// Another worker with the same bucket and the same queue
async fn another(worker: &Worker, redis_url: &str, objects: &Objects) -> Worker {
    let (mut other, _) = self::worker(redis_url, regulus(Mode::Normal).await).await;
    other.s3 = bucket(objects.clone(), None, IfMatch::Checked).await;
    other.redaction_retries = worker.redaction_retries.clone();
    other
}

fn read(objects: &Objects, path: &str) -> Value {
    serde_json::from_slice(&objects.lock().unwrap()[path]).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retry_completes_a_pending_redaction() {
    let (mut worker, objects) = worker(&idle_redis().await, regulus(Mode::ServerError).await).await;
    worker.process_job("job_1").await.unwrap();

    let metadata = read(&objects, METADATA);
    assert_eq!(metadata["job"]["status"], "transcribed");
    assert_eq!(metadata["job"]["redaction"], "pending");
    assert_eq!(metadata["redaction_attempts"], 1);
    assert!(!objects.lock().unwrap().contains_key(REDACTED));

    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Retry(2));
    worker.regulus = regulus(Mode::Normal).await;
    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Done);

    let metadata = read(&objects, METADATA);
    let stored_sha256 = |path| sha256(&objects.lock().unwrap()[path]);
    assert_eq!(metadata["original_sha256"], stored_sha256(ORIGINAL));
    let job = &metadata["job"];
    assert_eq!(job["redaction"], "completed");
    assert_eq!(job["redaction_detail"], Value::Null);
    assert_eq!(
        job["redaction_record"],
        json!({
            "redactions": {"ACCOUNT": 1}, "audit": audit(), "sha256": stored_sha256(REDACTED),
        })
    );
    // The API returns the job. The original's hash would let a reader test guesses.
    assert!(!job.to_string().contains(&stored_sha256(ORIGINAL)));
    let redacted = read(&objects, REDACTED).to_string();
    assert!(redacted.contains("[REDACTED:ACCOUNT]") && !redacted.contains("1234"));

    // A completed job is left alone, even if regulus is down again.
    worker.regulus = regulus(Mode::ServerError).await;
    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Done);
    assert_eq!(read(&objects, METADATA), metadata);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_original_is_not_redacted() {
    let (mut worker, objects) = worker(&idle_redis().await, regulus(Mode::ServerError).await).await;
    worker.process_job("job_1").await.unwrap();
    worker.regulus = regulus(Mode::Normal).await;
    let changed = objects.lock().unwrap()[ORIGINAL].to_vec();
    let changed = String::from_utf8(changed).unwrap().replace("1234", "5678");
    objects
        .lock()
        .unwrap()
        .insert(ORIGINAL.to_string(), changed.into());

    let mut attempts = 1;
    while let Next::Retry(failed) = worker.redact_again("job_1").await.unwrap() {
        attempts += 1;
        assert_eq!(failed, attempts);
    }
    let job = &read(&objects, METADATA)["job"];
    assert_eq!(job["redaction"], "failed");
    assert_eq!(
        job["redaction_detail"],
        "the stored original is missing or has changed"
    );
    assert!(!objects.lock().unwrap().contains_key(REDACTED));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_deleted_during_a_retry_stays_deleted() {
    let (mut worker, objects) = worker(&idle_redis().await, regulus(Mode::ServerError).await).await;
    worker.process_job("job_1").await.unwrap();

    let deleted = objects.clone();
    let check = async move || {
        deleted.lock().unwrap().clear();
        Json(json!({
            "decision": "allow", "texts": ["account <ACCOUNT_1>"], "redactions": {"ACCOUNT": 1},
        }))
    };
    worker.regulus = connect(serve(Router::new().route("/v1/check", any(check))).await);
    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Done);
    assert!(objects.lock().unwrap().is_empty());

    // An earlier attempt stopped before it could clean up.
    objects
        .lock()
        .unwrap()
        .insert(REDACTED.to_string(), Bytes::new());
    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Done);
    assert!(objects.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_cannot_be_queued_again_is_failed() {
    let url = redis("ZADD").await;
    let (worker, objects) = worker(&url, regulus(Mode::ServerError).await).await;
    worker.process_job("job_1").await.unwrap();
    let job = &read(&objects, METADATA)["job"];
    assert_eq!(job["redaction"], "failed");
    assert_eq!(job["redaction_detail"], "regulus answered with status 500");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_error_in_the_retry_queue_does_not_stop_the_worker() {
    let (worker, _) = worker(&redis("EVAL").await, regulus(Mode::Normal).await).await;
    assert!(worker.retry_redaction(Utc::now()).await.is_err());
    let running = tokio::time::timeout(Duration::from_millis(300), worker.run()).await;
    assert!(running.is_err(), "the worker stopped: {running:?}");
}

/// Needs Redis: set `REDIS_URL`.
#[tokio::test(flavor = "multi_thread")]
async fn retries_follow_the_queue_until_the_attempts_run_out() {
    let Ok(redis_url) = std::env::var("REDIS_URL") else {
        eprintln!("skipped: REDIS_URL is not set");
        return;
    };
    let (mut worker, objects) = worker(&redis_url, regulus(Mode::ServerError).await).await;
    worker.process_job("job_1").await.unwrap();

    // The first retry is due after 30 seconds.
    let now = Utc::now();
    let in_an_hour = now + Duration::from_secs(3600);
    assert!(!worker.retry_redaction(now).await.unwrap());

    // A claimed job is hidden from other workers until the claim runs out.
    let retries = worker.redaction_retries.clone();
    let claimed = retries.claim(in_an_hour).await.unwrap();
    assert_eq!(claimed.unwrap().job_id, "job_1");
    assert_eq!(retries.claim(in_an_hour).await.unwrap(), None);

    // Without regulus, jobs stay in the queue.
    let day = now + Duration::from_secs(24 * 3600);
    let regulus = worker.regulus.take();
    assert!(!worker.retry_redaction(day).await.unwrap());
    worker.regulus = regulus;

    let mut retried = 0;
    while worker.retry_redaction(day).await.unwrap() {
        retried += 1;
        let job = &read(&objects, METADATA)["job"];
        let expected = if retried < 7 { "pending" } else { "failed" };
        assert_eq!(job["redaction"], expected, "retry {retried}");
    }
    assert_eq!(retried, 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_without_a_stored_result_stays_in_the_queue() {
    let (worker, objects) = worker(&idle_redis().await, regulus(Mode::Normal).await).await;
    // An error leaves the job claimed. `Next::Done` would take it out of the queue.
    assert!(worker.redact_again("job_1").await.is_err());
    assert!(!objects.lock().unwrap().contains_key(REDACTED));
}

/// Needs Redis: set `REDIS_URL`.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_removes_only_its_own_claim() {
    let Ok(redis_url) = std::env::var("REDIS_URL") else {
        eprintln!("skipped: REDIS_URL is not set");
        return;
    };
    let (worker, _) = worker(&redis_url, None).await;
    let retries = &worker.redaction_retries;
    let after_hours = |hours: u64| Utc::now() + Duration::from_secs(hours * 3600);

    // The first claim runs out, and another worker takes the job and schedules it again.
    retries.schedule("job_1", 1).await.unwrap();
    let first = retries.claim(after_hours(1)).await.unwrap().unwrap();
    let second = retries.claim(after_hours(2)).await.unwrap().unwrap();
    retries.remove(&first).await.unwrap();
    assert!(retries.claim(after_hours(3)).await.unwrap().is_some());
    retries.schedule("job_1", 2).await.unwrap();
    retries.remove(&second).await.unwrap();

    let last = retries.claim(after_hours(4)).await.unwrap().unwrap();
    retries.remove(&last).await.unwrap();
    assert_eq!(retries.claim(after_hours(5)).await.unwrap(), None);
}

/// Needs Redis: set `REDIS_URL`.
#[tokio::test(flavor = "multi_thread")]
async fn a_retry_that_is_due_before_pending_is_stored_is_not_lost() {
    let Ok(redis_url) = std::env::var("REDIS_URL") else {
        eprintln!("skipped: REDIS_URL is not set");
        return;
    };
    let (mut first, objects) = worker(&redis_url, regulus(Mode::ServerError).await).await;
    let second = another(&first, &redis_url, &objects).await;
    let hold = Arc::new(Hold::default());
    first.s3 = bucket(objects.clone(), Some(hold.clone()), IfMatch::Checked).await;
    let first = tokio::spawn(async move { first.process_job("job_1").await });
    tokio::time::timeout(Duration::from_secs(10), hold.reached.notified())
        .await
        .expect("the first worker stores the metadata");

    // The first retry is due while the first worker is still storing `pending`, and so is the
    // next one, after the claim has run out.
    let now = Utc::now();
    for seconds in [31, 1000] {
        let due = now + Duration::from_secs(seconds);
        assert!(second.retry_redaction(due).await.unwrap());
        assert_eq!(read(&objects, METADATA)["job"]["status"], "in_progress");
    }

    hold.released.notify_one();
    first.await.unwrap().unwrap();
    assert_eq!(read(&objects, METADATA)["job"]["redaction"], "pending");

    let in_an_hour = now + Duration::from_secs(3600);
    assert!(second.retry_redaction(in_an_hour).await.unwrap());
    assert_eq!(read(&objects, METADATA)["job"]["redaction"], "completed");
    let day = now + Duration::from_secs(24 * 3600);
    assert!(!second.retry_redaction(day).await.unwrap());
}

/// Hold `worker`'s writes of the job's metadata.
async fn hold(worker: &mut Worker, objects: &Objects) -> Arc<Hold> {
    let hold = Arc::new(Hold::default());
    worker.s3 = bucket(objects.clone(), Some(hold.clone()), IfMatch::Checked).await;
    hold
}

async fn reached(hold: &Hold) {
    tokio::time::timeout(Duration::from_secs(10), hold.reached.notified())
        .await
        .expect("the worker stores the metadata");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_attempt_does_not_overwrite_a_newer_result() {
    let (mut first, objects) = worker(&idle_redis().await, regulus(Mode::ServerError).await).await;
    first.process_job("job_1").await.unwrap();
    let second = another(&first, &idle_redis().await, &objects).await;

    // The first worker's attempt fails, and it is slow to store that.
    let hold = hold(&mut first, &objects).await;
    let late = tokio::spawn(async move { first.redact_again("job_1").await });
    reached(&hold).await;

    // Meanwhile the second worker redacts the job.
    assert_eq!(second.redact_again("job_1").await.unwrap(), Next::Done);
    let completed = read(&objects, METADATA);
    assert_eq!(completed["job"]["redaction"], "completed");

    // The first worker's write comes after the second's, and is refused.
    hold.released.notify_one();
    assert_eq!(late.await.unwrap().unwrap(), Next::Superseded);
    assert_eq!(read(&objects, METADATA), completed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transcription_result_does_not_overwrite_a_changed_job() {
    let (mut worker, objects) = worker(&idle_redis().await, regulus(Mode::Normal).await).await;
    let hold = hold(&mut worker, &objects).await;
    let job = tokio::spawn(async move { worker.process_job("job_1").await });
    reached(&hold).await;

    let mut changed = read(&objects, METADATA);
    changed["priority"] = json!("high");
    objects
        .lock()
        .unwrap()
        .insert(METADATA.to_string(), changed.to_string().into());

    hold.released.notify_one();
    assert!(job.await.unwrap().is_err());
    assert_eq!(read(&objects, METADATA), changed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_store_without_conditional_writes_is_written_as_before() {
    let (mut worker, objects) = worker(&idle_redis().await, regulus(Mode::ServerError).await).await;
    worker.s3 = bucket(objects.clone(), None, IfMatch::Unsupported).await;
    worker.process_job("job_1").await.unwrap();
    assert_eq!(read(&objects, METADATA)["job"]["redaction"], "pending");
    assert!(!worker.conditional_writes.load(Ordering::Relaxed));

    worker.regulus = regulus(Mode::Normal).await;
    assert_eq!(worker.redact_again("job_1").await.unwrap(), Next::Done);
    assert_eq!(read(&objects, METADATA)["job"]["redaction"], "completed");
}

/// Needs Redis: set `REDIS_URL`.
#[tokio::test(flavor = "multi_thread")]
async fn an_attempt_that_outlives_its_claim_schedules_nothing() {
    let Ok(redis_url) = std::env::var("REDIS_URL") else {
        eprintln!("skipped: REDIS_URL is not set");
        return;
    };
    let (mut first, objects) = worker(&redis_url, regulus(Mode::ServerError).await).await;
    first.process_job("job_1").await.unwrap();
    let second = another(&first, &redis_url, &objects).await;
    let retries = first.redaction_retries.clone();

    // The first worker claims the first retry, which fails, and is slow to store that.
    let hold = hold(&mut first, &objects).await;
    let now = Utc::now();
    let due = now + Duration::from_secs(31);
    let late = tokio::spawn(async move { first.retry_redaction(due).await });
    reached(&hold).await;

    // Its claim runs out, and the second worker claims the job and redacts it.
    let after_the_claim = due + Duration::from_secs(16 * 60);
    assert!(second.retry_redaction(after_the_claim).await.unwrap());
    let completed = read(&objects, METADATA);
    assert_eq!(completed["job"]["redaction"], "completed");

    // The first worker's write comes after the second's. It is refused, and the first worker
    // does not put the job back in the queue.
    hold.released.notify_one();
    assert!(late.await.unwrap().unwrap());
    assert_eq!(read(&objects, METADATA), completed);
    let day = now + Duration::from_secs(24 * 3600);
    assert_eq!(retries.claim(day).await.unwrap(), None);
}
