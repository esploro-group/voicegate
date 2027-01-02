//! Transcription job models

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};
use uuid::Uuid;

/// Job status
#[derive(Debug, Clone, Copy, PartialEq, Eq, SerdeSerialize, SerdeDeserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    InProgress,
    Transcribed,
    Failed,
}

/// Job type
#[derive(Debug, Clone, Copy, PartialEq, Eq, SerdeSerialize, SerdeDeserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobType {
    Async,
    Stream,
}

/// Job priority level
#[derive(Debug, Clone, Copy, PartialEq, Eq, SerdeSerialize, SerdeDeserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum JobPriority {
    Realtime,
    High,
    #[default]
    Standard,
    Low,
    Batch,
}

/// Job submit request (follows the Rev.ai job API shape)
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct JobSubmitRequest {
    /// URL of audio/video file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_url: Option<String>,

    /// S3 source configuration for large files
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_config: Option<SourceConfig>,

    /// ISO 639-1 language code (default: en)
    #[serde(default = "default_language")]
    pub language: String,

    /// Expected number of speakers (for diarization)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speakers_count: Option<u8>,

    /// Number of audio channels with separate speakers
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speaker_channels_count: Option<u8>,

    /// ID of pre-created custom vocabulary
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_vocabulary_id: Option<String>,

    /// Inline custom vocabularies
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_vocabularies: Option<Vec<InlineVocabulary>>,

    /// Skip speaker diarization
    #[serde(default)]
    pub skip_diarization: bool,

    /// Skip automatic punctuation
    #[serde(default)]
    pub skip_punctuation: bool,

    /// Remove filler words (um, uh, etc.)
    #[serde(default)]
    pub remove_disfluencies: bool,

    /// Replace profanity with asterisks
    #[serde(default)]
    pub filter_profanity: bool,

    /// Webhook URL for job completion notification
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callback_url: Option<String>,

    /// Custom metadata string (max 512 chars)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,

    /// Auto-delete job after N seconds (max 30 days)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delete_after_seconds: Option<u32>,

    /// Job priority
    #[serde(default)]
    pub priority: JobPriority,

    // NLP features
    /// Extract sentiment from transcript
    #[serde(default)]
    pub extract_sentiment: bool,

    /// Extract named entities (people, places, organizations)
    #[serde(default)]
    pub extract_entities: bool,

    /// Extract topics and keywords
    #[serde(default)]
    pub extract_topics: bool,

    /// Generate summary of transcript
    #[serde(default)]
    pub summarize: bool,

    /// Maximum words for summary (default: 150)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary_max_words: Option<usize>,
}

fn default_language() -> String {
    "en".to_string()
}

/// S3 source configuration
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct SourceConfig {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_headers: Option<std::collections::HashMap<String, String>>,
}

/// Inline vocabulary for job submission
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct InlineVocabulary {
    pub phrases: Vec<String>,
}

/// State of a job's redacted transcript
#[derive(Debug, Clone, Copy, PartialEq, Eq, SerdeSerialize, SerdeDeserialize)]
#[serde(rename_all = "snake_case")]
pub enum RedactionStatus {
    /// There is no redacted transcript yet. The worker will try again.
    Pending,
    /// The redacted transcript is stored next to the original
    Completed,
    /// Every attempt failed. There is no redacted transcript, and no more attempts.
    Failed,
}

/// What a completed redaction removed, and the evidence for it
#[derive(Debug, Clone, PartialEq, Eq, SerdeSerialize, SerdeDeserialize)]
pub struct RedactionRecord {
    /// Number of matches by pattern name
    pub redactions: BTreeMap<String, usize>,

    /// Where regulus recorded the redaction. Absent if it recorded nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<AuditRef>,

    /// SHA-256 of the stored redacted transcript
    pub sha256: String,
}

/// Position of an event on regulus's hash-chained audit trail
#[derive(Debug, Clone, PartialEq, Eq, SerdeSerialize, SerdeDeserialize)]
pub struct AuditRef {
    pub chain_index: u64,
    pub event_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_event_hash: Option<String>,
}

/// Transcription job (follows the Rev.ai job API shape)
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct Job {
    /// Job ID (format: job_xxx)
    pub id: String,

    /// Job status
    pub status: JobStatus,

    /// Job type
    #[serde(rename = "type")]
    pub job_type: JobType,

    /// Detected/specified language
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,

    /// Job creation timestamp
    pub created_on: DateTime<Utc>,

    /// Job completion timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_on: Option<DateTime<Utc>>,

    /// Audio duration in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<f64>,

    /// Source media URL
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_url: Option<String>,

    /// Custom metadata
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<String>,

    /// Error message if status is failed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,

    /// Detailed error information
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_detail: Option<String>,

    /// State of the redacted transcript. Absent if redaction was off when the job ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redaction: Option<RedactionStatus>,

    /// Why the last attempt failed, if redaction is pending or failed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redaction_detail: Option<String>,

    /// Set when redaction completed
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redaction_record: Option<RedactionRecord>,
}

impl Job {
    /// Create a new job with generated ID
    pub fn new(job_type: JobType, language: Option<String>) -> Self {
        Self {
            id: format!("job_{}", Uuid::new_v4().simple()),
            status: JobStatus::InProgress,
            job_type,
            language,
            created_on: Utc::now(),
            completed_on: None,
            duration_seconds: None,
            media_url: None,
            metadata: None,
            failure: None,
            failure_detail: None,
            redaction: None,
            redaction_detail: None,
            redaction_record: None,
        }
    }

    /// Mark job as completed
    pub fn complete(&mut self, duration_seconds: f64) {
        self.status = JobStatus::Transcribed;
        self.completed_on = Some(Utc::now());
        self.duration_seconds = Some(duration_seconds);
    }

    /// Mark job as failed
    pub fn fail(&mut self, message: &str, detail: Option<&str>) {
        self.status = JobStatus::Failed;
        self.completed_on = Some(Utc::now());
        self.failure = Some(message.to_string());
        self.failure_detail = detail.map(|s| s.to_string());
    }
}

/// Internal job metadata stored in S3
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct JobMetadata {
    pub job: Job,
    pub tenant_id: String,
    pub priority: JobPriority,
    pub config: JobConfig,
    pub s3_audio_key: Option<String>,
    pub s3_transcript_key: Option<String>,
    /// S3 key for NLP results (if NLP was enabled)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub s3_nlp_key: Option<String>,
    /// SHA-256 of the stored original transcript. Kept off [`Job`], which the API returns:
    /// with it, a reader of the redacted version could test guesses for short redacted
    /// values, such as a sort code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_sha256: Option<String>,
    /// Failed attempts to redact the transcript
    #[serde(default)]
    pub redaction_attempts: u32,
}

/// Job configuration
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
pub struct JobConfig {
    pub speakers_count: Option<u8>,
    pub speaker_channels_count: Option<u8>,
    pub custom_vocabulary_id: Option<String>,
    pub skip_diarization: bool,
    pub skip_punctuation: bool,
    pub remove_disfluencies: bool,
    pub filter_profanity: bool,
    pub callback_url: Option<String>,
    pub delete_after_seconds: Option<u32>,

    // NLP configuration
    #[serde(default)]
    pub extract_sentiment: bool,
    #[serde(default)]
    pub extract_entities: bool,
    #[serde(default)]
    pub extract_topics: bool,
    #[serde(default)]
    pub summarize: bool,
    #[serde(default = "default_summary_max_words")]
    pub summary_max_words: usize,
}

fn default_summary_max_words() -> usize {
    150
}

impl JobConfig {
    /// Check if any NLP feature is enabled
    pub fn has_nlp_enabled(&self) -> bool {
        self.extract_sentiment || self.extract_entities || self.extract_topics || self.summarize
    }
}

impl From<&JobSubmitRequest> for JobConfig {
    fn from(req: &JobSubmitRequest) -> Self {
        Self {
            speakers_count: req.speakers_count,
            speaker_channels_count: req.speaker_channels_count,
            custom_vocabulary_id: req.custom_vocabulary_id.clone(),
            skip_diarization: req.skip_diarization,
            skip_punctuation: req.skip_punctuation,
            remove_disfluencies: req.remove_disfluencies,
            filter_profanity: req.filter_profanity,
            callback_url: req.callback_url.clone(),
            delete_after_seconds: req.delete_after_seconds,
            extract_sentiment: req.extract_sentiment,
            extract_entities: req.extract_entities,
            extract_topics: req.extract_topics,
            summarize: req.summarize,
            summary_max_words: req.summary_max_words.unwrap_or(150),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_job_new() {
        let job = Job::new(JobType::Async, Some("en".to_string()));

        assert!(job.id.starts_with("job_"));
        assert_eq!(job.status, JobStatus::InProgress);
        assert_eq!(job.job_type, JobType::Async);
        assert_eq!(job.language, Some("en".to_string()));
        assert!(job.completed_on.is_none());
        assert!(job.duration_seconds.is_none());
        assert!(job.failure.is_none());
    }

    #[test]
    fn test_job_complete() {
        let mut job = Job::new(JobType::Async, None);
        job.complete(120.5);

        assert_eq!(job.status, JobStatus::Transcribed);
        assert!(job.completed_on.is_some());
        assert_eq!(job.duration_seconds, Some(120.5));
    }

    #[test]
    fn test_job_fail() {
        let mut job = Job::new(JobType::Stream, None);
        job.fail("Audio format not supported", Some("Expected WAV, got MP3"));

        assert_eq!(job.status, JobStatus::Failed);
        assert!(job.completed_on.is_some());
        assert_eq!(job.failure, Some("Audio format not supported".to_string()));
        assert_eq!(
            job.failure_detail,
            Some("Expected WAV, got MP3".to_string())
        );
    }

    #[test]
    fn test_job_priority_default() {
        let priority: JobPriority = Default::default();
        assert_eq!(priority, JobPriority::Standard);
    }

    #[test]
    fn test_job_config_has_nlp_enabled() {
        let mut config = JobConfig {
            speakers_count: None,
            speaker_channels_count: None,
            custom_vocabulary_id: None,
            skip_diarization: false,
            skip_punctuation: false,
            remove_disfluencies: false,
            filter_profanity: false,
            callback_url: None,
            delete_after_seconds: None,
            extract_sentiment: false,
            extract_entities: false,
            extract_topics: false,
            summarize: false,
            summary_max_words: 150,
        };

        assert!(!config.has_nlp_enabled());

        config.extract_sentiment = true;
        assert!(config.has_nlp_enabled());

        config.extract_sentiment = false;
        config.extract_entities = true;
        assert!(config.has_nlp_enabled());
    }

    #[test]
    fn test_job_status_serialization() {
        let status = JobStatus::InProgress;
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, "\"in_progress\"");

        let status: JobStatus = serde_json::from_str("\"transcribed\"").unwrap();
        assert_eq!(status, JobStatus::Transcribed);
    }

    #[test]
    fn test_job_type_serialization() {
        let job_type = JobType::Async;
        let json = serde_json::to_string(&job_type).unwrap();
        assert_eq!(json, "\"async\"");

        let job_type: JobType = serde_json::from_str("\"stream\"").unwrap();
        assert_eq!(job_type, JobType::Stream);
    }

    #[test]
    fn test_job_priority_serialization() {
        let priority = JobPriority::High;
        let json = serde_json::to_string(&priority).unwrap();
        assert_eq!(json, "\"high\"");

        let priority: JobPriority = serde_json::from_str("\"batch\"").unwrap();
        assert_eq!(priority, JobPriority::Batch);
    }

    #[test]
    fn test_job_submit_request_default_language() {
        let json = r#"{"media_url": "https://example.com/audio.mp3"}"#;
        let request: JobSubmitRequest = serde_json::from_str(json).unwrap();
        assert_eq!(request.language, "en");
    }

    #[test]
    fn test_job_config_from_request() {
        let request = JobSubmitRequest {
            media_url: Some("https://example.com/audio.mp3".to_string()),
            source_config: None,
            language: "en".to_string(),
            speakers_count: Some(2),
            speaker_channels_count: None,
            custom_vocabulary_id: Some("vocab_123".to_string()),
            custom_vocabularies: None,
            skip_diarization: true,
            skip_punctuation: false,
            remove_disfluencies: true,
            filter_profanity: false,
            callback_url: Some("https://example.com/callback".to_string()),
            metadata: None,
            delete_after_seconds: Some(86400),
            priority: JobPriority::High,
            extract_sentiment: true,
            extract_entities: false,
            extract_topics: true,
            summarize: false,
            summary_max_words: Some(200),
        };

        let config = JobConfig::from(&request);

        assert_eq!(config.speakers_count, Some(2));
        assert_eq!(config.custom_vocabulary_id, Some("vocab_123".to_string()));
        assert!(config.skip_diarization);
        assert!(!config.skip_punctuation);
        assert!(config.remove_disfluencies);
        assert!(!config.filter_profanity);
        assert_eq!(
            config.callback_url,
            Some("https://example.com/callback".to_string())
        );
        assert_eq!(config.delete_after_seconds, Some(86400));
        assert!(config.extract_sentiment);
        assert!(!config.extract_entities);
        assert!(config.extract_topics);
        assert!(!config.summarize);
        assert_eq!(config.summary_max_words, 200);
    }
}
