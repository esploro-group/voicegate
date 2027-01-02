//! Transcript handlers

use bytes::Bytes;

use crate::state::AppState;
use voicegate_common::{Job, JobMetadata, JobStatus, RedactionStatus, Transcript, VoicegateError};

/// The stored versions of a transcript
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptVersion {
    Original,
    Redacted,
}

impl TranscriptVersion {
    pub fn as_str(self) -> &'static str {
        match self {
            TranscriptVersion::Original => "original",
            TranscriptVersion::Redacted => "redacted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "original" => Some(TranscriptVersion::Original),
            "redacted" => Some(TranscriptVersion::Redacted),
            _ => None,
        }
    }

    /// Choose the version to serve, or refuse. While redaction is on, or if it was on when
    /// the job ran, a missing redacted transcript is never replaced by the original.
    pub fn select(
        requested: Option<Self>,
        job: &Job,
        redaction_enabled: bool,
    ) -> Result<Self, VoicegateError> {
        let redaction_applies = redaction_enabled || job.redaction.is_some();
        match (requested, redaction_applies) {
            (None | Some(Self::Original), false) => Ok(Self::Original),
            (Some(Self::Redacted), false) => Err(VoicegateError::Conflict(
                "No redacted transcript: redaction is off".to_string(),
            )),
            // Who may read the original is a policy decision (#28).
            (Some(Self::Original), true) => Err(VoicegateError::Forbidden(
                "Reading the original transcript needs a policy check, which is not available yet"
                    .to_string(),
            )),
            (None | Some(Self::Redacted), true) => match job.redaction {
                Some(RedactionStatus::Completed) => Ok(Self::Redacted),
                Some(RedactionStatus::Pending) => Err(VoicegateError::Conflict(format!(
                    "Transcript redaction pending: {}",
                    job.redaction_detail.as_deref().unwrap_or("no details")
                ))),
                Some(RedactionStatus::Failed) => Err(VoicegateError::Conflict(format!(
                    "Transcript redaction failed: {}",
                    job.redaction_detail.as_deref().unwrap_or("no details")
                ))),
                None => Err(VoicegateError::Conflict(
                    "Transcript not redacted: redaction was off in the worker when the job ran"
                        .to_string(),
                )),
            },
        }
    }
}

/// Keep the exact object bytes for source references, including JSON whitespace.
pub struct StoredTranscript {
    pub bytes: Bytes,
    pub duration_seconds: Option<f64>,
    pub version: TranscriptVersion,
}

impl StoredTranscript {
    pub fn parse(&self) -> Result<Transcript, VoicegateError> {
        serde_json::from_slice(&self.bytes)
            .map_err(|e| VoicegateError::Internal(format!("Failed to parse transcript: {e}")))
    }
}

/// Get a stored version of the transcript for a completed job
pub async fn get_transcript(
    state: &AppState,
    tenant_id: &str,
    job_id: &str,
    requested: Option<TranscriptVersion>,
) -> Result<StoredTranscript, VoicegateError> {
    // Get job metadata to verify ownership and status
    let metadata_key = format!("jobs/{}/metadata.json", job_id);
    let metadata = get_job_metadata(state, &metadata_key).await?;

    if metadata.tenant_id != tenant_id {
        return Err(VoicegateError::NotFound(format!(
            "Job {} not found",
            job_id
        )));
    }

    match metadata.job.status {
        JobStatus::InProgress => Err(VoicegateError::Conflict(
            "Job not yet completed".to_string(),
        )),
        JobStatus::Failed => Err(VoicegateError::Conflict(format!(
            "Job failed: {}",
            metadata
                .job
                .failure
                .unwrap_or_else(|| "Unknown error".to_string())
        ))),
        JobStatus::Transcribed => {
            let version = TranscriptVersion::select(
                requested,
                &metadata.job,
                state.config.redaction.enabled(),
            )?;

            // Fetch transcript from S3
            let transcript_key = match version {
                TranscriptVersion::Original => format!("jobs/{}/transcript.json", job_id),
                TranscriptVersion::Redacted => format!("jobs/{}/transcript.redacted.json", job_id),
            };
            let response = state
                .s3
                .get_object()
                .bucket(&state.config.storage.bucket)
                .key(&transcript_key)
                .send()
                .await
                .map_err(|e| {
                    VoicegateError::Storage(format!("Failed to fetch transcript: {}", e))
                })?;

            let body = response.body.collect().await.map_err(|e| {
                VoicegateError::Storage(format!("Failed to read transcript: {}", e))
            })?;

            Ok(StoredTranscript {
                bytes: body.into_bytes(),
                duration_seconds: metadata.job.duration_seconds,
                version,
            })
        }
    }
}

/// Helper to fetch job metadata from S3
async fn get_job_metadata(state: &AppState, key: &str) -> Result<JobMetadata, VoicegateError> {
    let response = state
        .s3
        .get_object()
        .bucket(&state.config.storage.bucket)
        .key(key)
        .send()
        .await
        .map_err(|e| VoicegateError::NotFound(format!("Job not found: {}", e)))?;

    let body = response
        .body
        .collect()
        .await
        .map_err(|e| VoicegateError::Storage(format!("Failed to read job data: {}", e)))?;

    let metadata: JobMetadata = serde_json::from_slice(&body.into_bytes())
        .map_err(|e| VoicegateError::Internal(format!("Failed to parse job: {}", e)))?;

    Ok(metadata)
}

#[cfg(test)]
mod tests;
