//! Transcript handlers

use bytes::Bytes;

use crate::state::AppState;
use voicegate_common::{JobMetadata, JobStatus, Transcript, VoicegateError};

/// Keep the exact object bytes for source references, including JSON whitespace.
pub struct StoredTranscript {
    pub bytes: Bytes,
    pub duration_seconds: Option<f64>,
}

impl StoredTranscript {
    pub fn parse(&self) -> Result<Transcript, VoicegateError> {
        serde_json::from_slice(&self.bytes)
            .map_err(|e| VoicegateError::Internal(format!("Failed to parse transcript: {e}")))
    }
}

/// Get transcript for a completed job
pub async fn get_transcript(
    state: &AppState,
    tenant_id: &str,
    job_id: &str,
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
        JobStatus::InProgress => {
            return Err(VoicegateError::Conflict(
                "Job not yet completed".to_string(),
            ));
        }
        JobStatus::Failed => {
            return Err(VoicegateError::Conflict(format!(
                "Job failed: {}",
                metadata
                    .job
                    .failure
                    .unwrap_or_else(|| "Unknown error".to_string())
            )));
        }
        JobStatus::Transcribed => {
            // Fetch transcript from S3
            let transcript_key = format!("jobs/{}/transcript.json", job_id);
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
