use std::sync::{Arc, Mutex};

use aws_sdk_s3::config::{BehaviorVersion, Credentials, Region};
use axum::{Json, Router, extract::State, http::StatusCode, routing::put};
use serde_json::{Value, json};
use voicegate_common::{JobType, Monologue, RedactionConfig};

use super::stub::{Mode, Stub, serve};
use super::*;

const CARD: &str = "4 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1";
const IBAN: &str = "GB82 WEST 1234 5698 7654 32";
const EMAIL: &str = "sam@example.com";
const PRIVATE: &[(&str, &str)] = &[(CARD, "CARD_NUMBER"), (IBAN, "IBAN"), (EMAIL, "EMAIL")];

/// One element per word, punctuation mark or space, timed like the ASR engines do it.
fn monologue(speaker: u32, text: &str) -> Monologue {
    let mut m = Monologue::new(speaker);
    let mut at = 0.0;
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            m.add_punctuation(" ");
        }
        for piece in word.split_inclusive(['.', '@', '?']) {
            let core = piece.trim_end_matches(['.', '@', '?']);
            if !core.is_empty() {
                m.add_word(core, at, at + 0.25, 0.9);
                at += 0.5;
            }
            if core.len() < piece.len() {
                m.add_punctuation(&piece[core.len()..]);
            }
        }
    }
    m
}

fn call() -> Transcript {
    let mut t = Transcript::new().with_detected_language(Some("en".to_string()));
    t.monologues = vec![
        monologue(0, "Can I take the card number? Please read it out."),
        monologue(1, &format!("It is {CARD}. My IBAN is {IBAN}.")),
        monologue(1, &format!("Send the receipt to {EMAIL} please. Thanks.")),
    ];
    t
}

fn job() -> Job {
    let mut job = Job::new(JobType::Async, None);
    job.id = "job_1".to_string();
    job.complete(60.0);
    job
}

/// Everything about a transcript except the text of its elements
fn without_values(transcript: &Transcript) -> Value {
    let mut value = serde_json::to_value(transcript).unwrap();
    for m in value["monologues"].as_array_mut().unwrap() {
        for e in m["elements"].as_array_mut().unwrap() {
            e["value"] = Value::Null;
        }
    }
    value
}

#[derive(Default)]
struct Store {
    objects: Mutex<Vec<(String, Value)>>,
}

async fn bucket(status: StatusCode) -> (S3Client, Arc<Store>) {
    let store = Arc::new(Store::default());
    let save = async move |State(s): State<Arc<Store>>, uri: axum::http::Uri, Json(body)| {
        s.objects
            .lock()
            .unwrap()
            .push((uri.path().to_string(), body));
        status
    };
    let router = Router::new()
        .route("/bucket/{*key}", put(save))
        .with_state(store.clone());
    let config = aws_sdk_s3::Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .credentials_provider(Credentials::new("test", "test", None, None, "fixture"))
        .region(Region::new("us-east-1"))
        .force_path_style(true)
        .endpoint_url(serve(router).await)
        .build();
    (S3Client::from_conf(config), store)
}

fn regulus(url: String, timeout_ms: u64) -> Regulus {
    let config = RedactionConfig {
        regulus_url: Some(url),
        timeout_ms,
    };
    Regulus::new(&config, None).unwrap().unwrap()
}

fn kept(text: &str) -> Part {
    Part::Kept(text.to_string())
}

fn removed(pattern: &str) -> Part {
    Part::Redacted {
        pattern: pattern.to_string(),
    }
}

#[test]
fn segments_are_sentences_with_their_elements() {
    let mut t = Transcript::new();
    t.monologues = vec![
        monologue(0, "Hi. Is it sam@example.com? Yes"),
        Monologue::new(1),
        monologue(1, "It is."),
    ];
    let found = segments(&t);
    let texts: Vec<(usize, &str)> = found
        .iter()
        .map(|s| (s.monologue, s.text.as_str()))
        .collect();
    assert_eq!(
        texts,
        [
            (0, "Hi."),
            (0, " Is it sam@example.com?"),
            (0, " Yes"),
            (2, "It is."),
        ]
    );
    assert_eq!(found[0].elements, 0..2);
    assert_eq!(found[1].elements.start, 2);
    assert_eq!(found[2].elements.end, t.monologues[0].elements.len());
}

#[tokio::test]
async fn redacts_every_element_of_a_match_and_keeps_all_timings() {
    let original = call();
    let redacted = redact_transcript(&original, &Stub::new(Mode::Normal, PRIVATE))
        .await
        .unwrap();

    assert_eq!(without_values(&redacted), without_values(&original));
    let text = redacted.to_plain_text();
    assert!(!text.contains(|c: char| c.is_ascii_digit() && c != '0' && c != '1'));
    for private in ["4", "WEST", "GB82", "sam", "example"] {
        assert!(!text.contains(private), "{private} in {text}");
    }
    // 16 digits and the 15 spaces between them
    assert_eq!(text.matches("[REDACTED:CARD_NUMBER]").count(), 31);
    assert!(text.contains("It is [REDACTED:CARD_NUMBER]"));
    assert!(text.contains("[REDACTED:CARD_NUMBER]. My IBAN is [REDACTED:IBAN]"));
    assert!(text.contains("[REDACTED:EMAIL] please."));
}

#[tokio::test]
async fn partly_matched_elements_are_redacted_whole() {
    let mut original = Transcript::new();
    original.monologues = vec![monologue(0, "ref A4111 ok")];
    let redacted = redact_transcript(&original, &Stub::new(Mode::Normal, &[("4111", "ID")]))
        .await
        .unwrap();
    assert_eq!(redacted.to_plain_text(), "Speaker 0: ref [REDACTED:ID] ok");
}

#[test]
fn ambiguous_matches_cover_every_possibility() {
    let spans = |original, parts: &[Part]| {
        redacted_spans(original, parts).map(|spans| {
            spans
                .into_iter()
                .map(|(range, _)| (range.start, range.end))
                .collect::<Vec<_>>()
        })
    };
    // "b" is either the second or the fourth character, so both may have been removed.
    assert_eq!(
        spans("abcbd", &[removed("X"), kept("b"), removed("Y")]),
        Some(vec![(0, 3), (2, 5)])
    );
    assert_eq!(
        spans("a 5 5 z", &[kept("a "), removed("X"), kept(" z")]),
        Some(vec![(2, 5)])
    );
    assert_eq!(
        spans("é5ü", &[kept("é"), removed("X"), kept("ü")]),
        Some(vec![(2, 3)])
    );
    assert_eq!(
        spans("ab", &[removed("X"), removed("Y")]),
        Some(vec![(0, 1), (1, 2)])
    );

    assert_eq!(spans("abc", &[kept("abc")]), Some(vec![]));
    for parts in [
        vec![kept("abd")],
        vec![kept("abc"), removed("X")],
        vec![kept("x"), removed("X"), kept("c")],
        vec![kept("a"), removed("X"), kept("x"), removed("Y"), kept("c")],
        vec![removed("X"), removed("X"), removed("X"), removed("X")],
        vec![kept("ab"), removed("X"), kept("bc")],
    ] {
        assert_eq!(spans("abc", &parts), None, "{parts:?}");
    }
}

#[tokio::test]
async fn stores_the_redacted_transcript_through_the_real_client() {
    let url = Stub::new(Mode::Normal, PRIVATE).serve().await;
    let (s3, store) = bucket(StatusCode::OK).await;
    let (original, mut job) = (call(), job());

    let redacted = redact_job(
        &s3,
        "bucket",
        &mut job,
        &original,
        &regulus(url, 5_000).for_job("desk", "job_1"),
    )
    .await
    .unwrap();

    assert_eq!(job.redaction, Some(RedactionStatus::Completed));
    assert_eq!(job.redaction_detail, None);
    let objects = store.objects.lock().unwrap();
    assert_eq!(
        *objects,
        [(
            "/bucket/jobs/job_1/transcript.redacted.json".to_string(),
            serde_json::to_value(&redacted).unwrap()
        )]
    );
    assert!(!objects[0].1.to_string().contains("WEST"));
}

#[tokio::test]
async fn failures_leave_the_job_pending_and_store_nothing() {
    for (mode, reason) in [
        (Mode::ServerError, "regulus answered with status 500"),
        (Mode::WrongLength, "expected 6 redacted texts, got 5"),
        (Mode::TimesOut, "regulus timed out"),
    ] {
        let stub = Stub::new(mode, PRIVATE);
        let regulus = regulus(stub.clone().serve().await, 200);
        let (s3, store) = bucket(StatusCode::OK).await;

        let mut stubbed = job();
        let result = redact_job(&s3, "bucket", &mut stubbed, &call(), &stub).await;
        assert!(result.is_none(), "{mode:?}");

        let mut real = job();
        let client = regulus.for_job("desk", "job_1");
        let result = redact_job(&s3, "bucket", &mut real, &call(), &client).await;
        assert!(result.is_none(), "{mode:?}");

        for job in [stubbed, real] {
            assert_eq!(job.redaction, Some(RedactionStatus::Pending));
            assert_eq!(job.redaction_detail.as_deref(), Some(reason));
        }
        assert!(store.objects.lock().unwrap().is_empty(), "{mode:?}");
    }
}

#[tokio::test]
async fn only_a_stored_redaction_is_readable_while_redaction_is_on() {
    let (s3, _) = bucket(StatusCode::OK).await;
    let original = call();
    for (stub, expected) in [
        (None, Some(original.to_plain_text())),
        (Some(Stub::new(Mode::ServerError, PRIVATE)), None),
    ] {
        let readable =
            readable_transcript(&s3, "bucket", &mut job(), &original, stub.as_ref()).await;
        assert_eq!(readable.map(|t| t.to_plain_text()), expected);
    }
    let stub = Stub::new(Mode::Normal, PRIVATE);
    let readable = readable_transcript(&s3, "bucket", &mut job(), &original, Some(&stub)).await;
    let text = readable.unwrap().to_plain_text();
    assert!(text.contains("[REDACTED:IBAN]") && !text.contains("WEST"));
}

#[tokio::test]
async fn the_client_sends_its_token() {
    let check = async |headers: axum::http::HeaderMap| {
        if headers["authorization"] == "Bearer secret" {
            Ok(Json(
                json!({"decision": "allow", "texts": ["hi"], "redactions": {}}),
            ))
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    };
    let url = serve(Router::new().route("/v1/check", axum::routing::post(check))).await;
    let config = RedactionConfig {
        regulus_url: Some(url),
        timeout_ms: 5_000,
    };
    let regulus = Regulus::new(&config, Some("secret".to_string()))
        .unwrap()
        .unwrap();
    let mut t = Transcript::new();
    t.monologues = vec![monologue(0, "hi")];
    assert!(
        redact_transcript(&t, &regulus.for_job("desk", "job_1"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn a_failed_write_leaves_the_job_pending() {
    let (s3, _) = bucket(StatusCode::FORBIDDEN).await;
    let mut job = job();
    let stub = Stub::new(Mode::Normal, PRIVATE);
    assert!(
        redact_job(&s3, "bucket", &mut job, &call(), &stub)
            .await
            .is_none()
    );
    assert_eq!(job.redaction, Some(RedactionStatus::Pending));
}

#[tokio::test]
async fn unexpected_answers_are_errors() {
    let answer = |body: Value| async move {
        let check = async move || Json(body);
        let url = serve(Router::new().route("/v1/check", axum::routing::post(check))).await;
        let mut t = Transcript::new();
        t.monologues = vec![monologue(0, "card 4111")];
        redact_transcript(&t, &regulus(url, 5_000).for_job("desk", "job_1"))
            .await
            .map(|t| t.to_plain_text())
    };
    let ok = json!({"decision": "allow", "texts": ["card <CARD_1>"], "redactions": {"CARD": 1}});
    assert_eq!(
        answer(ok).await.as_deref(),
        Ok("Speaker 0: card [REDACTED:CARD]")
    );
    for (body, error) in [
        (
            json!({"decision": "block", "texts": ["card 4111"], "redactions": {}}),
            RedactError::NotAllowed,
        ),
        (json!({"decision": "allow"}), RedactError::InvalidResponse),
        // A count without its token, and a token without its count
        (
            json!({"decision": "allow", "texts": ["card 4111"], "redactions": {"CARD": 1}}),
            RedactError::InvalidResponse,
        ),
        (
            json!({"decision": "allow", "texts": ["card <CARD_1>"], "redactions": {}}),
            RedactError::Mismatch,
        ),
        // Another replacement format must not be stored as if it were the spoken text.
        (
            json!({"decision": "allow", "texts": ["card ****"], "redactions": {}}),
            RedactError::Mismatch,
        ),
    ] {
        assert_eq!(answer(body).await, Err(error));
    }

    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let result = redact_transcript(&call(), &regulus(url, 5_000).for_job("desk", "job_1")).await;
    assert_eq!(result.unwrap_err(), RedactError::Unreachable);
}

#[test]
fn regulus_is_off_without_a_url_and_rejects_bad_settings() {
    let config = |url: Option<&str>, timeout_ms| RedactionConfig {
        regulus_url: url.map(str::to_string),
        timeout_ms,
    };
    assert!(Regulus::new(&config(None, 1), None).unwrap().is_none());
    for url in ["http://gateway/regulus", "http://gateway/regulus/"] {
        let regulus = Regulus::new(&config(Some(url), 1), None).unwrap().unwrap();
        assert_eq!(regulus.url.as_str(), "http://gateway/regulus/v1/check");
    }
    for bad in [
        config(Some("http://regulus"), 0),
        config(Some("ftp://regulus"), 1),
        config(Some("regulus"), 1),
    ] {
        assert!(Regulus::new(&bad, None).is_err());
    }
}
