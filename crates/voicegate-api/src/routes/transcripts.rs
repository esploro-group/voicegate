//! Transcript and caption routes
//!
//! Endpoints:
//! - GET /jobs/{id}/transcript - Get transcript
//! - GET /jobs/{id}/captions - Get captions (SRT/VTT)

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::handlers::transcripts::{self, StoredTranscript, TranscriptVersion};
use crate::middleware::auth::AuthenticatedUser;
use crate::state::AppState;
use voicegate_common::{ApiError, Transcript, VoicegateError, content_types};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/jobs/{id}/transcript", get(get_transcript))
        .route("/jobs/{id}/captions", get(get_captions))
}

/// Query parameters for captions
#[derive(Debug, Deserialize)]
pub struct CaptionsQuery {
    #[allow(dead_code)] // accepted for API-shape compatibility; not used yet
    pub speaker_channel: Option<u32>,
}

#[derive(Deserialize)]
struct TranscriptQuery {
    from: Option<f64>,
    to: Option<f64>,
    version: Option<String>,
}

#[derive(Serialize)]
struct Window {
    from: f64,
    to: f64,
}

#[derive(Serialize)]
struct TranscriptSource<'a> {
    job_id: &'a str,
    window: Window,
    transcript_sha256: String,
    version: &'static str,
}

/// Source information belongs to the response, never to the stored transcript.
#[derive(Serialize)]
struct TranscriptResponse<'a> {
    #[serde(flatten)]
    transcript: Transcript,
    source: TranscriptSource<'a>,
}

fn transcript_error(error: VoicegateError) -> (StatusCode, Json<ApiError>) {
    let status = match error {
        VoicegateError::NotFound(_) => StatusCode::NOT_FOUND,
        VoicegateError::Conflict(_) => StatusCode::CONFLICT,
        VoicegateError::Forbidden(_) => StatusCode::FORBIDDEN,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(error.into()))
}

fn invalid_window() -> (StatusCode, Json<ApiError>) {
    (
        StatusCode::BAD_REQUEST,
        Json(ApiError::bad_request(
            "Expected seconds satisfying 0 <= from < to <= recording duration",
        )),
    )
}

fn requested_version(
    query: &TranscriptQuery,
) -> Result<Option<TranscriptVersion>, (StatusCode, Json<ApiError>)> {
    let Some(version) = &query.version else {
        return Ok(None);
    };
    let version = TranscriptVersion::parse(version).ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(ApiError::bad_request(
                "Expected version to be original or redacted",
            )),
        )
    })?;
    Ok(Some(version))
}

/// GET /jobs/{id}/transcript - Get transcript
async fn get_transcript(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    query: Result<Query<TranscriptQuery>, QueryRejection>,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let Query(query) = query.map_err(|_| invalid_window())?;
    let version = requested_version(&query)?;
    // Determine output format from Accept header
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or(content_types::TRANSCRIPT_JSON);

    let stored = transcripts::get_transcript(&state, &user.tenant_id, &job_id, version)
        .await
        .map_err(transcript_error)?;
    transcript_response(&job_id, stored, query, accept)
}

fn transcript_response(
    job_id: &str,
    stored: StoredTranscript,
    query: TranscriptQuery,
    accept: &str,
) -> Result<Response, (StatusCode, Json<ApiError>)> {
    let mut transcript = stored.parse().map_err(transcript_error)?;
    let plain_text = accept.contains(content_types::PLAIN_TEXT);
    let windowed = query.from.is_some() || query.to.is_some();
    if plain_text && !windowed {
        return Ok((
            [(header::CONTENT_TYPE, content_types::PLAIN_TEXT)],
            transcript.to_plain_text(),
        )
            .into_response());
    }

    // Prefer the recording duration, which includes any trailing silence.
    let duration = stored.duration_seconds.unwrap_or_else(|| {
        transcript
            .monologues
            .iter()
            .flat_map(|m| &m.elements)
            .filter_map(|e| e.end_ts)
            .fold(0.0, f64::max)
    });
    let from = query.from.unwrap_or(0.0);
    let to = query.to.unwrap_or(duration);
    if windowed {
        if !(0.0 <= from && from < to && to <= duration) {
            return Err(invalid_window());
        }
        transcript.retain_window(from, to);
    }

    let source = TranscriptSource {
        job_id,
        window: Window { from, to },
        transcript_sha256: format!("{:x}", Sha256::digest(&stored.bytes)),
        version: stored.version.as_str(),
    };

    if plain_text {
        let mut text = transcript.to_plain_text();
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "[source: {job_id}, {}-{}, sha256 {}...]",
            source_time(from),
            source_time(to),
            &source.transcript_sha256[..8],
        ));
        Ok(([(header::CONTENT_TYPE, content_types::PLAIN_TEXT)], text).into_response())
    } else {
        let content_type = if accept.contains("application/json") {
            "application/json"
        } else {
            content_types::TRANSCRIPT_JSON
        };
        Ok((
            [(header::CONTENT_TYPE, content_type)],
            Json(TranscriptResponse { transcript, source }),
        )
            .into_response())
    }
}

fn source_time(seconds: f64) -> String {
    let millis = (seconds * 1000.0).round() as u64;
    let s = millis / 1000;
    let mut time = format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
    if !millis.is_multiple_of(1000) {
        time.push_str(&format!(".{:03}", millis % 1000));
    }
    time
}

/// GET /jobs/{id}/captions - Get captions (SRT/VTT)
async fn get_captions(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
    headers: HeaderMap,
    Query(_query): Query<CaptionsQuery>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    // Determine output format from Accept header
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or(content_types::SRT);

    let transcript = transcripts::get_transcript(&state, &user.tenant_id, &job_id, None)
        .await
        .and_then(|stored| stored.parse())
        .map_err(transcript_error)?;

    if accept.contains("text/vtt") {
        Ok((
            [(header::CONTENT_TYPE, content_types::VTT)],
            transcript.to_vtt(),
        )
            .into_response())
    } else {
        Ok((
            [(header::CONTENT_TYPE, content_types::SRT)],
            transcript.to_srt(),
        )
            .into_response())
    }
}

#[cfg(test)]
mod transcript_excerpt {
    use super::*;
    use axum::body::to_bytes;
    use serde_json::{Value, json};

    // Whitespace and key order deliberately differ from re-serialized JSON.
    const STORED: &[u8] = br#"{
        "detected_language": "en",
        "monologues": [
            {"speaker": 0, "elements": [
                {"type":"text","value":"Before","ts":0.0,"end_ts":1.0}
            ]},
            {"speaker": 1, "elements": [
                {"type":"text","value":"First","ts":0.8,"end_ts":2.0,"confidence":0.9},
                {"type":"punct","value":" "},
                {"type":"text","value":"second","ts":2.0,"end_ts":3.5},
                {"type":"punct","value":"."},
                {"type":"punct","value":" "},
                {"type":"text","value":"After","ts":3.0,"end_ts":4.0}
            ]}
        ]
    }"#;

    fn request(params: &str, accept: &str) -> Response {
        let uri = format!("/jobs/job_abc/transcript{params}").parse().unwrap();
        let Query(query) = Query::try_from_uri(&uri).unwrap();
        let stored = StoredTranscript {
            bytes: STORED.into(),
            duration_seconds: Some(5.0),
            version: TranscriptVersion::Original,
        };
        transcript_response("job_abc", stored, query, accept).into_response()
    }

    async fn body(params: &str, accept: &str) -> String {
        let response = request(params, accept);
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CONTENT_TYPE], accept);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn keeps_overlaps_and_hashes_the_full_stored_object() {
        let result: Value =
            serde_json::from_str(&body("?from=1&to=3", "application/json").await).unwrap();
        let original: Value = serde_json::from_slice(STORED).unwrap();
        let elements = original["monologues"][1]["elements"].as_array().unwrap();
        assert_eq!(
            result["monologues"],
            json!([{"speaker": 1, "elements": &elements[..4]}])
        );
        assert_eq!(result["detected_language"], "en");
        assert_eq!(
            result["source"],
            json!({
                "job_id": "job_abc",
                "window": {"from": 1.0, "to": 3.0},
                "transcript_sha256": format!("{:x}", Sha256::digest(STORED)),
                "version": "original"
            })
        );
    }

    #[tokio::test]
    async fn defaults_to_the_recording_bounds_including_silence() {
        let full: Value =
            serde_json::from_str(&body("", content_types::TRANSCRIPT_JSON).await).unwrap();
        let original: Value = serde_json::from_slice(STORED).unwrap();
        assert_eq!(full["monologues"], original["monologues"]);
        assert_eq!(full["source"]["window"], json!({"from": 0.0, "to": 5.0}));

        let start: Value =
            serde_json::from_str(&body("?to=0.5", "application/json").await).unwrap();
        assert_eq!(start["monologues"], json!([original["monologues"][0]]));
        assert_eq!(start["source"]["window"], json!({"from": 0.0, "to": 0.5}));

        let end: Value = serde_json::from_str(&body("?from=4", "application/json").await).unwrap();
        assert_eq!(end["monologues"], json!([]));
        assert_eq!(end["source"]["window"], json!({"from": 4.0, "to": 5.0}));
        assert_eq!(
            end["source"]["transcript_sha256"],
            full["source"]["transcript_sha256"]
        );
    }

    #[tokio::test]
    async fn missing_duration_falls_back_to_the_last_word_end() {
        let stored = StoredTranscript {
            bytes: STORED.into(),
            duration_seconds: None,
            version: TranscriptVersion::Original,
        };
        let query = TranscriptQuery {
            from: Some(3.5),
            to: None,
            version: None,
        };
        let response = transcript_response("job_abc", stored, query, "text/plain").unwrap();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.starts_with("Speaker 1: After\n[source: job_abc, 00:00:03.500-00:00:04, "));
    }

    #[tokio::test]
    async fn full_plain_text_has_no_source_line() {
        assert_eq!(
            body("", "text/plain").await,
            "Speaker 0: Before\n\nSpeaker 1: First second. After"
        );
    }

    #[tokio::test]
    async fn plain_text_ends_with_the_source_line() {
        let hash = format!("{:x}", Sha256::digest(STORED));
        let prefix = &hash[..8];
        assert_eq!(
            body("?from=1.25&to=3", "text/plain").await,
            format!(
                "Speaker 1: First second.\n[source: job_abc, 00:00:01.250-00:00:03, sha256 {prefix}...]"
            )
        );
        assert_eq!(
            body("?from=4", "text/plain").await,
            format!("[source: job_abc, 00:00:04-00:00:05, sha256 {prefix}...]")
        );
    }

    #[test]
    fn rejects_invalid_windows() {
        for params in [
            "?from=-1",
            "?from=2&to=1",
            "?from=2&to=2",
            "?to=0",
            "?from=5",
            "?to=5.1",
            "?from=NaN",
            "?to=inf",
        ] {
            let response = request(params, "application/json");
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{params}");
        }
    }
}
