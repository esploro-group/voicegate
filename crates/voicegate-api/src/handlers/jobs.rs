//! Job management handlers

use aws_sdk_s3::primitives::ByteStream;

use crate::state::AppState;
use voicegate_common::{
    Job, JobConfig, JobMetadata, JobPriority, JobStatus, JobSubmitRequest, JobType, VoicegateError,
};

/// Submit a new transcription job
pub async fn submit_job(
    state: &AppState,
    tenant_id: &str,
    request: JobSubmitRequest,
) -> Result<Job, VoicegateError> {
    // Validate request
    if request.media_url.is_none() && request.source_config.is_none() {
        return Err(VoicegateError::BadRequest(
            "Either media_url or source_config is required".to_string(),
        ));
    }

    // Create job
    let mut job = Job::new(JobType::Async, Some(request.language.clone()));
    job.media_url = request.media_url.clone();
    job.metadata = request.metadata.clone();

    // Create job metadata
    let metadata = JobMetadata {
        job: job.clone(),
        tenant_id: tenant_id.to_string(),
        priority: request.priority,
        config: JobConfig::from(&request),
        s3_audio_key: None,
        s3_transcript_key: None,
        s3_nlp_key: None,
        original_sha256: None,
        redaction_attempts: 0,
    };

    // Store job metadata in S3
    let metadata_json = serde_json::to_string(&metadata)
        .map_err(|e| VoicegateError::Internal(format!("Failed to serialize job: {}", e)))?;

    let key = format!("jobs/{}/metadata.json", job.id);
    state
        .s3
        .put_object()
        .bucket(&state.config.storage.bucket)
        .key(&key)
        .body(ByteStream::from(metadata_json.into_bytes()))
        .content_type("application/json")
        .send()
        .await
        .map_err(|e| VoicegateError::Storage(format!("Failed to store job: {}", e)))?;

    // Queue job for processing
    let queue_key = format!("queue:jobs:{}", request.priority.queue_name());
    let _: () = redis::cmd("LPUSH")
        .arg(&queue_key)
        .arg(&job.id)
        .query_async(&mut state.redis.clone())
        .await
        .map_err(|e| VoicegateError::Queue(format!("Failed to queue job: {}", e)))?;

    tracing::info!(
        job_id = %job.id,
        tenant_id = %tenant_id,
        priority = ?request.priority,
        "Job submitted"
    );

    Ok(job)
}

/// List jobs for a tenant
pub async fn list_jobs(
    state: &AppState,
    tenant_id: &str,
    limit: u32,
    starting_after: Option<&str>,
) -> Result<Vec<Job>, VoicegateError> {
    // List objects in S3 with prefix
    let prefix = "jobs/";

    let mut request = state
        .s3
        .list_objects_v2()
        .bucket(&state.config.storage.bucket)
        .prefix(prefix)
        .max_keys(limit as i32);

    if let Some(start) = starting_after {
        request = request.start_after(format!("jobs/{}/", start));
    }

    let response = request
        .send()
        .await
        .map_err(|e| VoicegateError::Storage(format!("Failed to list jobs: {}", e)))?;

    let mut jobs = Vec::new();

    if let Some(contents) = response.contents {
        for object in contents {
            if let Some(key) = object.key
                && key.ends_with("/metadata.json")
            {
                // Fetch job metadata
                if let Ok(metadata) = get_job_metadata(state, &key).await
                    && metadata.tenant_id == tenant_id
                {
                    jobs.push(metadata.job);
                }
            }
        }
    }

    Ok(jobs)
}

/// Get a specific job
pub async fn get_job(
    state: &AppState,
    tenant_id: &str,
    job_id: &str,
) -> Result<Job, VoicegateError> {
    let key = format!("jobs/{}/metadata.json", job_id);
    let metadata = get_job_metadata(state, &key).await?;

    if metadata.tenant_id != tenant_id {
        return Err(VoicegateError::NotFound(format!(
            "Job {} not found",
            job_id
        )));
    }

    Ok(metadata.job)
}

pub enum DeleteOutcome {
    Deleted,
    Denied { reason: String, rule_text: String },
    Held { request_id: String },
    Unavailable,
}

/// Delete a job
pub async fn delete_job(
    state: &AppState,
    user: &crate::middleware::auth::AuthenticatedUser,
    job_id: &str,
    request: crate::closegate::DeleteRequest,
) -> Result<DeleteOutcome, VoicegateError> {
    use crate::closegate::Decision;
    let tenant_id = &user.tenant_id;
    // Get job to verify ownership and status
    let key = format!("jobs/{}/metadata.json", job_id);
    let metadata = get_job_metadata(state, &key).await?;

    if &metadata.tenant_id != tenant_id {
        return Err(VoicegateError::NotFound(format!(
            "Job {} not found",
            job_id
        )));
    }

    if metadata.job.status == JobStatus::InProgress {
        return Err(VoicegateError::Conflict(
            "Cannot delete job in progress".to_string(),
        ));
    }

    if let Some(gate) = &state.closegate {
        // Outside jobs/ so the evidence survives a successful delete.
        let result = gate
            .check(user, job_id, request, async |record| {
                let key = format!("audit/closegate/{job_id}/{}.json", uuid::Uuid::new_v4());
                state
                    .s3
                    .put_object()
                    .bucket(&state.config.storage.bucket)
                    .key(key)
                    .body(ByteStream::from(serde_json::to_vec(&record)?))
                    .content_type("application/json")
                    .send()
                    .await?;
                Ok(())
            })
            .await;
        match result {
            Ok(Decision::Allow) => {}
            Ok(Decision::Deny { reason, rule_text }) => {
                return Ok(DeleteOutcome::Denied { reason, rule_text });
            }
            Ok(Decision::RequiresHumanApproval { request_id }) => {
                return Ok(DeleteOutcome::Held { request_id });
            }
            Err(error) => {
                tracing::warn!(%job_id, %error, "Closegate sign-off unavailable");
                return Ok(DeleteOutcome::Unavailable);
            }
        }
    }

    // Delete all objects under jobs/{job_id}/
    let prefix = format!("jobs/{}/", job_id);
    let objects = state
        .s3
        .list_objects_v2()
        .bucket(&state.config.storage.bucket)
        .prefix(&prefix)
        .send()
        .await
        .map_err(|e| VoicegateError::Storage(format!("Failed to list job objects: {}", e)))?;

    if let Some(contents) = objects.contents {
        for object in contents {
            if let Some(key) = object.key {
                state
                    .s3
                    .delete_object()
                    .bucket(&state.config.storage.bucket)
                    .key(&key)
                    .send()
                    .await
                    .map_err(|e| {
                        VoicegateError::Storage(format!("Failed to delete {}: {}", key, e))
                    })?;
            }
        }
    }

    tracing::info!(job_id = %job_id, tenant_id = %tenant_id, "Job deleted");

    Ok(DeleteOutcome::Deleted)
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

// Helper trait for priority queue names
trait PriorityQueue {
    fn queue_name(&self) -> &'static str;
}

impl PriorityQueue for JobPriority {
    fn queue_name(&self) -> &'static str {
        match self {
            JobPriority::Realtime => "realtime",
            JobPriority::High => "high",
            JobPriority::Standard => "standard",
            JobPriority::Low => "low",
            JobPriority::Batch => "batch",
        }
    }
}
