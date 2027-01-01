//! Error types and API error responses

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// API error response (follows the Rev.ai job API shape)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    /// Error code
    pub error: String,

    /// Human-readable error message
    pub message: String,

    /// Additional error details
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl ApiError {
    pub fn new(error: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            message: message.into(),
            details: None,
        }
    }

    pub fn with_details(mut self, details: serde_json::Value) -> Self {
        self.details = Some(details);
        self
    }

    // Common error constructors

    pub fn unauthorized() -> Self {
        Self::new("unauthorized", "Invalid or missing API key")
    }

    pub fn not_found(resource: &str) -> Self {
        Self::new("not_found", format!("{} not found", resource))
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new("bad_request", message)
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new("conflict", message)
    }

    pub fn internal_error() -> Self {
        Self::new("internal_error", "An internal error occurred")
    }

    pub fn rate_limited() -> Self {
        Self::new(
            "rate_limited",
            "Rate limit exceeded. Please try again later.",
        )
    }
}

/// Application error type
#[derive(Error, Debug)]
pub enum VoicegateError {
    #[error("Authentication failed: {0}")]
    Auth(String),

    #[error("Resource not found: {0}")]
    NotFound(String),

    #[error("Invalid request: {0}")]
    BadRequest(String),

    #[error("Forbidden: {0}")]
    Forbidden(String),

    #[error("Conflict: {0}")]
    Conflict(String),

    #[error("Rate limited")]
    RateLimited,

    #[error("Storage error: {0}")]
    Storage(String),

    #[error("ASR error: {0}")]
    Asr(String),

    #[error("Audio processing error: {0}")]
    Audio(String),

    #[error("Database error: {0}")]
    Database(String),

    #[error("Queue error: {0}")]
    Queue(String),

    #[error("Internal error: {0}")]
    Internal(String),
}

impl From<VoicegateError> for ApiError {
    fn from(err: VoicegateError) -> Self {
        match err {
            VoicegateError::Auth(msg) => ApiError::new("unauthorized", msg),
            VoicegateError::NotFound(msg) => ApiError::new("not_found", msg),
            VoicegateError::BadRequest(msg) => ApiError::new("bad_request", msg),
            VoicegateError::Forbidden(msg) => ApiError::new("forbidden", msg),
            VoicegateError::Conflict(msg) => ApiError::new("conflict", msg),
            VoicegateError::RateLimited => ApiError::rate_limited(),
            VoicegateError::Storage(msg) => ApiError::new("storage_error", msg),
            VoicegateError::Asr(msg) => ApiError::new("asr_error", msg),
            VoicegateError::Audio(msg) => ApiError::new("audio_error", msg),
            VoicegateError::Database(msg) => ApiError::new("database_error", msg),
            VoicegateError::Queue(msg) => ApiError::new("queue_error", msg),
            VoicegateError::Internal(msg) => ApiError::new("internal_error", msg),
        }
    }
}
