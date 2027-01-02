//! HTTP client for the Voicegate API.

use std::path::Path;
use std::time::{Duration, Instant};

use reqwest::{Client, StatusCode, multipart};
use thiserror::Error;
use tokio_util::io::ReaderStream;
use voicegate_common::{Account, Job, JobStatus, Transcript};

/// Client error types
#[derive(Error, Debug)]
pub enum ClientError {
    #[error("Authentication failed: {0}")]
    Unauthorized(String),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Bad request: {0}")]
    BadRequest(String),

    #[error("Rate limited. Please try again later.")]
    RateLimited,

    #[error("Timeout waiting for job completion")]
    Timeout,

    #[error("Network error: {0}")]
    Network(#[from] reqwest::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// A structured refusal returned by a policy gate.
    #[error("API error: HTTP 403 Forbidden: {}", refusal_body(reason, clause))]
    Refused { reason: String, clause: String },

    /// An HTTP status without a more specific error mapping.
    #[error("API error: HTTP {0}")]
    Http(StatusCode),

    #[error("API error: {0}")]
    Api(String),
}

// The server emits compact JSON with these field names. Preserve the existing
// refusal message for CLI callers while exposing the individual fields.
fn refusal_body(reason: &str, clause: &str) -> serde_json::Value {
    serde_json::json!({ "reason": reason, "rule_text": clause })
}

#[derive(serde::Deserialize)]
struct GateRefusal {
    reason: String,
    rule_text: String,
}

/// Options for transcription
#[derive(Debug, Default)]
pub struct TranscribeOptions {
    pub language: Option<String>,
    pub speakers_count: Option<u8>,
    pub skip_diarization: bool,
    pub skip_punctuation: bool,
    pub remove_disfluencies: bool,
    pub filter_profanity: bool,
    pub vocabulary_id: Option<String>,
    pub priority: Option<String>,
    pub callback_url: Option<String>,
}

/// Voicegate API client
pub struct VoicegateClient {
    client: Client,
    endpoint: String,
    api_key: String,
}

impl VoicegateClient {
    /// Create a new client
    pub fn new(endpoint: &str, api_key: &str) -> Self {
        Self {
            client: Client::new(),
            endpoint: endpoint.trim_end_matches('/').to_string(),
            api_key: api_key.to_string(),
        }
    }

    /// Build the API URL
    fn url(&self, path: &str) -> String {
        format!("{}/speechtotext/v1{}", self.endpoint, path)
    }

    /// Add authorization header
    fn auth_header(&self) -> String {
        format!("Bearer {}", self.api_key)
    }

    /// Handle API response
    async fn handle_response<T: serde::de::DeserializeOwned>(
        &self,
        response: reqwest::Response,
    ) -> Result<T, ClientError> {
        let status = response.status();

        if status.is_success() {
            let data = response.json::<T>().await?;
            Ok(data)
        } else {
            Err(Self::response_error(response).await)
        }
    }

    /// Classify unsuccessful responses for both JSON and empty-body endpoints.
    async fn response_error(response: reqwest::Response) -> ClientError {
        let status = response.status();
        match status {
            StatusCode::UNAUTHORIZED => ClientError::Unauthorized("Invalid API key".to_string()),
            StatusCode::NOT_FOUND => {
                ClientError::NotFound(response.text().await.unwrap_or_default())
            }
            StatusCode::TOO_MANY_REQUESTS => ClientError::RateLimited,
            StatusCode::BAD_REQUEST => {
                ClientError::BadRequest(response.text().await.unwrap_or_default())
            }
            StatusCode::FORBIDDEN => {
                let Ok(body) = response.bytes().await else {
                    return ClientError::Http(status);
                };
                match serde_json::from_slice::<GateRefusal>(&body) {
                    Ok(refusal) => ClientError::Refused {
                        reason: refusal.reason,
                        clause: refusal.rule_text,
                    },
                    Err(_) => ClientError::Http(status),
                }
            }
            _ => ClientError::Http(status),
        }
    }

    /// Submit a transcription job from URL
    pub async fn submit_url(
        &self,
        media_url: &str,
        options: TranscribeOptions,
    ) -> Result<Job, ClientError> {
        let mut body = serde_json::json!({
            "media_url": media_url,
        });

        if let Some(lang) = &options.language {
            body["language"] = serde_json::json!(lang);
        }
        if let Some(count) = options.speakers_count {
            body["speakers_count"] = serde_json::json!(count);
        }
        if options.skip_diarization {
            body["skip_diarization"] = serde_json::json!(true);
        }
        if options.skip_punctuation {
            body["skip_punctuation"] = serde_json::json!(true);
        }
        if options.remove_disfluencies {
            body["remove_disfluencies"] = serde_json::json!(true);
        }
        if options.filter_profanity {
            body["filter_profanity"] = serde_json::json!(true);
        }
        if let Some(vocab_id) = &options.vocabulary_id {
            body["custom_vocabulary_id"] = serde_json::json!(vocab_id);
        }
        if let Some(priority) = &options.priority {
            body["priority"] = serde_json::json!(priority);
        }
        if let Some(callback) = &options.callback_url {
            body["callback_url"] = serde_json::json!(callback);
        }

        let response = self
            .client
            .post(self.url("/jobs"))
            .header("Authorization", self.auth_header())
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// Submit a transcription job by streaming a file from disk.
    pub async fn submit_file(
        &self,
        file_path: &Path,
        options: TranscribeOptions,
    ) -> Result<Job, ClientError> {
        let file = tokio::fs::File::open(file_path).await?;
        let file_len = file.metadata().await?.len();
        let filename = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("audio")
            .to_string();

        let mime_type = self.infer_mime_type(&filename);
        let body = reqwest::Body::wrap_stream(ReaderStream::new(file));
        let file_part = multipart::Part::stream_with_length(body, file_len)
            .file_name(filename)
            .mime_str(&mime_type)
            .map_err(|e| ClientError::Api(e.to_string()))?;

        let mut form = multipart::Form::new().part("media", file_part);

        if let Some(lang) = &options.language {
            form = form.text("language", lang.clone());
        }
        if let Some(count) = options.speakers_count {
            form = form.text("speakers_count", count.to_string());
        }
        if options.skip_diarization {
            form = form.text("skip_diarization", "true");
        }
        if options.skip_punctuation {
            form = form.text("skip_punctuation", "true");
        }
        if options.remove_disfluencies {
            form = form.text("remove_disfluencies", "true");
        }
        if options.filter_profanity {
            form = form.text("filter_profanity", "true");
        }
        if let Some(vocab_id) = &options.vocabulary_id {
            form = form.text("custom_vocabulary_id", vocab_id.clone());
        }
        if let Some(priority) = &options.priority {
            form = form.text("priority", priority.clone());
        }

        let response = self
            .client
            .post(self.url("/jobs"))
            .header("Authorization", self.auth_header())
            .multipart(form)
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// Get job details
    pub async fn get_job(&self, job_id: &str) -> Result<Job, ClientError> {
        let response = self
            .client
            .get(self.url(&format!("/jobs/{}", job_id)))
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// List jobs
    pub async fn list_jobs(
        &self,
        limit: u32,
        starting_after: Option<&str>,
    ) -> Result<Vec<Job>, ClientError> {
        let mut url = format!("/jobs?limit={}", limit);
        if let Some(cursor) = starting_after {
            url.push_str(&format!("&starting_after={}", cursor));
        }

        let response = self
            .client
            .get(self.url(&url))
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// Delete a job
    pub async fn delete_job(&self, job_id: &str) -> Result<(), ClientError> {
        let response = self
            .client
            .delete(self.url(&format!("/jobs/{}", job_id)))
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        if response.status().is_success() {
            Ok(())
        } else {
            Err(Self::response_error(response).await)
        }
    }

    /// Get transcript
    pub async fn get_transcript(&self, job_id: &str) -> Result<Transcript, ClientError> {
        let response = self
            .client
            .get(self.url(&format!("/jobs/{}/transcript", job_id)))
            .header("Authorization", self.auth_header())
            .header("Accept", "application/vnd.rev.transcript.v1.0+json")
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// Get account info
    pub async fn get_account(&self) -> Result<Account, ClientError> {
        let response = self
            .client
            .get(self.url("/account"))
            .header("Authorization", self.auth_header())
            .send()
            .await?;

        self.handle_response(response).await
    }

    /// Wait for job completion
    pub async fn wait_for_job(
        &self,
        job_id: &str,
        poll_interval: u64,
        timeout: u64,
    ) -> Result<Job, ClientError> {
        let start = Instant::now();
        let poll_duration = Duration::from_secs(poll_interval);
        let timeout_duration = Duration::from_secs(timeout);

        loop {
            let job = self.get_job(job_id).await?;

            match job.status {
                JobStatus::Transcribed | JobStatus::Failed => return Ok(job),
                JobStatus::InProgress => {
                    if start.elapsed() > timeout_duration {
                        return Err(ClientError::Timeout);
                    }
                    tokio::time::sleep(poll_duration).await;
                }
            }
        }
    }

    /// Infer MIME type from filename
    fn infer_mime_type(&self, filename: &str) -> String {
        let ext = filename.rsplit('.').next().unwrap_or("").to_lowercase();

        match ext.as_str() {
            "wav" => "audio/wav",
            "mp3" => "audio/mpeg",
            "mp4" | "m4a" => "audio/mp4",
            "flac" => "audio/flac",
            "ogg" | "opus" => "audio/ogg",
            "webm" => "audio/webm",
            _ => "application/octet-stream",
        }
        .to_string()
    }
}
