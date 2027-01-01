//! NLP results routes
//!
//! Endpoints:
//! - GET /jobs/{id}/nlp - Get all NLP results
//! - GET /jobs/{id}/nlp/sentiment - Get sentiment analysis
//! - GET /jobs/{id}/nlp/entities - Get named entities
//! - GET /jobs/{id}/nlp/topics - Get topics/keywords
//! - GET /jobs/{id}/nlp/summary - Get summary

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::IntoResponse,
    routing::get,
};

use crate::handlers::transcripts::TranscriptVersion;
use crate::middleware::auth::AuthenticatedUser;
use crate::state::AppState;
use voicegate_common::{ApiError, JobMetadata, JobStatus, NlpResults};

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/jobs/{id}/nlp", get(get_nlp_results))
        .route("/jobs/{id}/nlp/sentiment", get(get_sentiment))
        .route("/jobs/{id}/nlp/entities", get(get_entities))
        .route("/jobs/{id}/nlp/topics", get(get_topics))
        .route("/jobs/{id}/nlp/summary", get(get_summary))
}

/// GET /jobs/{id}/nlp - Get all NLP results
async fn get_nlp_results(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    let nlp_results = fetch_nlp_results(&state, &user.tenant_id, &job_id).await?;
    Ok(Json(nlp_results))
}

/// GET /jobs/{id}/nlp/sentiment - Get sentiment analysis
async fn get_sentiment(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    let nlp_results = fetch_nlp_results(&state, &user.tenant_id, &job_id).await?;

    match nlp_results.sentiment {
        Some(sentiment) => Ok(Json(sentiment)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                "Sentiment analysis not available for this job",
            )),
        )),
    }
}

/// GET /jobs/{id}/nlp/entities - Get named entities
async fn get_entities(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    let nlp_results = fetch_nlp_results(&state, &user.tenant_id, &job_id).await?;

    match nlp_results.entities {
        Some(entities) => Ok(Json(entities)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                "Entity extraction not available for this job",
            )),
        )),
    }
}

/// GET /jobs/{id}/nlp/topics - Get topics/keywords
async fn get_topics(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    let nlp_results = fetch_nlp_results(&state, &user.tenant_id, &job_id).await?;

    match nlp_results.topics {
        Some(topics) => Ok(Json(topics)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                "Topic extraction not available for this job",
            )),
        )),
    }
}

/// GET /jobs/{id}/nlp/summary - Get summary
async fn get_summary(
    State(state): State<Arc<AppState>>,
    user: AuthenticatedUser,
    Path(job_id): Path<String>,
) -> Result<impl IntoResponse, (StatusCode, Json<ApiError>)> {
    let nlp_results = fetch_nlp_results(&state, &user.tenant_id, &job_id).await?;

    match nlp_results.summary {
        Some(summary) => Ok(Json(summary)),
        None => Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                "Summary not available for this job",
            )),
        )),
    }
}

/// Fetch NLP results for a job
async fn fetch_nlp_results(
    state: &AppState,
    tenant_id: &str,
    job_id: &str,
) -> Result<NlpResults, (StatusCode, Json<ApiError>)> {
    // First verify job ownership
    let metadata_key = format!("jobs/{}/metadata.json", job_id);
    let metadata_response = state
        .s3
        .get_object()
        .bucket(&state.config.storage.bucket)
        .key(&metadata_key)
        .send()
        .await
        .map_err(|_| {
            (
                StatusCode::NOT_FOUND,
                Json(ApiError::new(
                    "not_found",
                    format!("Job {} not found", job_id),
                )),
            )
        })?;

    let metadata_body = metadata_response.body.collect().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiError::new(
                "internal_error",
                format!("Failed to read job: {}", e),
            )),
        )
    })?;

    let metadata: JobMetadata =
        serde_json::from_slice(&metadata_body.into_bytes()).map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiError::new(
                    "internal_error",
                    format!("Failed to parse job: {}", e),
                )),
            )
        })?;

    // Verify tenant ownership
    if metadata.tenant_id != tenant_id {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                format!("Job {} not found", job_id),
            )),
        ));
    }

    // The results quote the transcript, so they follow the same rule.
    if metadata.job.status == JobStatus::Transcribed {
        TranscriptVersion::select(None, &metadata.job, state.config.redaction.enabled())
            .map_err(|e| (StatusCode::CONFLICT, Json(e.into())))?;
    }

    // Check if NLP results exist
    let Some(nlp_key) = metadata.s3_nlp_key else {
        return Err((
            StatusCode::NOT_FOUND,
            Json(ApiError::new(
                "not_found",
                "NLP analysis was not performed for this job",
            )),
        ));
    };

    // Fetch NLP results
    let nlp_response = state
        .s3
        .get_object()
        .bucket(&state.config.storage.bucket)
        .key(&nlp_key)
        .send()
        .await
        .map_err(|_| {
            (
                StatusCode::NOT_FOUND,
                Json(ApiError::new("not_found", "NLP results not found")),
            )
        })?;

    let nlp_body = nlp_response.body.collect().await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiError::new(
                "internal_error",
                format!("Failed to read NLP results: {}", e),
            )),
        )
    })?;

    let nlp_results: NlpResults = serde_json::from_slice(&nlp_body.into_bytes()).map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiError::new(
                "internal_error",
                format!("Failed to parse NLP results: {}", e),
            )),
        )
    })?;

    Ok(nlp_results)
}
