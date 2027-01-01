//! Worker implementation

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use aws_sdk_s3::Client as S3Client;
use aws_sdk_s3::primitives::ByteStream;
use redis::aio::ConnectionManager;
use sled::Db;

use crate::asr::{AsrEngine, build_engine};
use crate::audio::AudioProcessor;
#[cfg(feature = "nlp")]
use crate::nlp::{NlpEngine, NlpEngineConfig, NlpProcessorConfig, TranscriptNlpProcessor};
use crate::postprocess::{PostProcessConfig, TranscriptPostProcessor};
use crate::redaction::{self, Regulus};
use voicegate_common::{AppConfig, ControlPlaneClient, JobMetadata, VocabularyMetadata};

/// Priority queues to poll (in order)
const QUEUES: &[&str] = &[
    "queue:jobs:realtime",
    "queue:jobs:high",
    "queue:jobs:standard",
    "queue:jobs:low",
    "queue:jobs:batch",
];

/// Worker for processing transcription jobs
pub struct Worker {
    config: AppConfig,
    s3: S3Client,
    redis: ConnectionManager,
    #[allow(dead_code)] // opened at startup, not read yet
    cache: Arc<Db>,
    asr: Box<dyn AsrEngine>,
    audio_processor: AudioProcessor,
    /// Shared by all jobs; `None` if it could not be loaded at startup
    #[cfg(feature = "nlp")]
    nlp: Option<Arc<NlpEngine>>,
    control: ControlPlaneClient,
    /// Redacts transcripts; `None` when redaction is off
    regulus: Option<Regulus>,
    running: AtomicBool,
}

impl Worker {
    pub async fn new(config: AppConfig, use_gpu: bool) -> anyhow::Result<Self> {
        // Initialize ASR engine first: a missing model stops startup before any connection
        let asr = build_engine(&config.asr, use_gpu)?;
        let provenance = asr.provenance();
        tracing::info!(
            engine = %provenance.engine,
            model_id = %provenance.model_id,
            model_revision = ?provenance.model_revision,
            model_sha256 = %provenance.model_sha256,
            "ASR engine ready: {}",
            asr.model_info()
        );

        let regulus = Regulus::new(
            &config.redaction,
            std::env::var("VOICEGATE_REGULUS_TOKEN").ok(),
        )?;

        // Initialize the NLP engine. NLP is an optional extra on a job, so transcription
        // carries on without it.
        #[cfg(feature = "nlp")]
        let nlp = load_nlp_engine(&NlpEngineConfig::default());

        // Initialize S3 client
        let aws_config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let s3 = S3Client::new(&aws_config);

        // Initialize Redis connection
        let redis_client = redis::Client::open(config.redis.url.as_str())?;
        let redis = ConnectionManager::new(redis_client).await?;

        // Initialize local cache
        let cache = Arc::new(sled::open("/tmp/voicegate-worker-cache")?);

        // Initialize audio processor
        let audio_processor = AudioProcessor::new();

        // Initialize Control Plane client
        let control_url = std::env::var("VOICEGATE_CONTROL_PLANE_URL")
            .unwrap_or_else(|_| "http://localhost:8081".to_string());
        let internal_secret = std::env::var("VOICEGATE_INTERNAL_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string());
        let control = ControlPlaneClient::new(&control_url, &internal_secret);

        Ok(Self {
            config,
            s3,
            redis,
            cache,
            asr,
            audio_processor,
            #[cfg(feature = "nlp")]
            nlp,
            control,
            regulus,
            running: AtomicBool::new(true),
        })
    }

    /// Run the worker loop
    pub async fn run(&self) -> anyhow::Result<()> {
        tracing::info!("Worker started, polling for jobs...");

        while self.running.load(Ordering::SeqCst) {
            // Poll queues in priority order
            let mut found_job = false;

            for queue in QUEUES {
                if let Some(job_id) = self.pop_job(queue).await? {
                    found_job = true;
                    if let Err(e) = self.process_job(&job_id).await {
                        tracing::error!(job_id = %job_id, error = %e, "Failed to process job");
                    }
                    break; // Process one job at a time
                }
            }

            if !found_job {
                // No jobs available, wait before polling again
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }

        Ok(())
    }

    /// Pop a job from the queue
    async fn pop_job(&self, queue: &str) -> anyhow::Result<Option<String>> {
        let result: Option<String> = redis::cmd("RPOP")
            .arg(queue)
            .query_async(&mut self.redis.clone())
            .await?;
        Ok(result)
    }

    /// Process a transcription job
    async fn process_job(&self, job_id: &str) -> anyhow::Result<()> {
        tracing::info!(job_id = %job_id, "Processing job");

        // Fetch job metadata from S3
        let metadata_key = format!("jobs/{}/metadata.json", job_id);
        let mut metadata = self.get_job_metadata(&metadata_key).await?;

        // Download audio file
        let audio_data = self.download_audio(&metadata).await?;

        // Process audio (decode, resample to 16kHz if needed)
        let samples = self.audio_processor.process(&audio_data)?;

        // Fetch custom vocabulary if configured
        let vocabulary = if let Some(vocab_id) = &metadata.config.custom_vocabulary_id {
            match self.fetch_vocabulary(vocab_id).await {
                Ok(phrases) => {
                    tracing::debug!(
                        job_id = %job_id,
                        vocab_id = %vocab_id,
                        phrases_count = phrases.len(),
                        "Using custom vocabulary"
                    );
                    phrases
                }
                Err(e) => {
                    tracing::warn!(
                        job_id = %job_id,
                        vocab_id = %vocab_id,
                        error = %e,
                        "Failed to fetch vocabulary, proceeding without"
                    );
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };

        // Run transcription
        let input_language = metadata.job.language.clone().unwrap_or_default();
        // Transcription is CPU-bound: keep it off the async scheduler's other tasks
        let mut transcript = tokio::task::block_in_place(|| {
            self.asr.transcribe(&samples, &input_language, &vocabulary)
        })?;

        // Apply post-processing if enabled
        if metadata.config.filter_profanity || metadata.config.remove_disfluencies {
            let post_config = PostProcessConfig {
                filter_profanity: metadata.config.filter_profanity,
                remove_disfluencies: metadata.config.remove_disfluencies,
            };
            let processor = TranscriptPostProcessor::new(&post_config);
            transcript = processor.process(transcript);

            tracing::debug!(
                job_id = %job_id,
                filter_profanity = %metadata.config.filter_profanity,
                remove_disfluencies = %metadata.config.remove_disfluencies,
                "Applied post-processing"
            );
        }

        // Update job.language with detected language if auto-detection was used
        if (input_language.is_empty() || input_language == "auto")
            && transcript.detected_language.is_some()
        {
            metadata.job.language = transcript.detected_language.clone();
            tracing::info!(
                job_id = %metadata.job.id,
                detected_language = ?metadata.job.language,
                "Set job language from auto-detection"
            );
        }

        // Calculate duration
        let duration_seconds = samples.len() as f64 / 16000.0;

        // Update job status
        metadata.job.complete(duration_seconds);

        // Store transcript
        let transcript_key = format!("jobs/{}/transcript.json", job_id);
        let transcript_json = serde_json::to_string(&transcript)?;
        self.s3
            .put_object()
            .bucket(&self.config.storage.bucket)
            .key(&transcript_key)
            .body(ByteStream::from(transcript_json.into_bytes()))
            .content_type("application/json")
            .send()
            .await?;

        // Update metadata
        metadata.s3_transcript_key = Some(transcript_key);

        let redactor = self
            .regulus
            .as_ref()
            .map(|regulus| regulus.for_job(&metadata.tenant_id, job_id));
        #[cfg_attr(not(feature = "nlp"), allow(unused_variables))]
        let readable = redaction::readable_transcript(
            &self.s3,
            &self.config.storage.bucket,
            &mut metadata.job,
            &transcript,
            redactor.as_ref(),
        )
        .await;

        // Run NLP analysis if enabled. Its results quote the transcript, so they come from
        // the version that reviewers may read.
        #[cfg(feature = "nlp")]
        if metadata.config.has_nlp_enabled()
            && let Some(transcript) = &readable
        {
            let nlp_results = self.nlp.as_ref().map(|engine| {
                let nlp_config = NlpProcessorConfig::from(&metadata.config);
                let processor = TranscriptNlpProcessor::new(engine.clone(), &nlp_config);
                // CPU-bound, like transcription
                tokio::task::block_in_place(|| processor.process(transcript, job_id))
            });
            if nlp_results.is_none() {
                tracing::warn!(job_id = %job_id, "NLP requested but unavailable, skipping");
            }

            if let Some(nlp_results) = nlp_results.filter(|results| results.has_results()) {
                // Store NLP results in S3
                let nlp_key = format!("jobs/{}/nlp.json", job_id);
                let nlp_json = serde_json::to_string(&nlp_results)?;
                self.s3
                    .put_object()
                    .bucket(&self.config.storage.bucket)
                    .key(&nlp_key)
                    .body(ByteStream::from(nlp_json.into_bytes()))
                    .content_type("application/json")
                    .send()
                    .await?;

                metadata.s3_nlp_key = Some(nlp_key);

                tracing::info!(
                    job_id = %job_id,
                    sentiment = metadata.config.extract_sentiment,
                    entities = metadata.config.extract_entities,
                    topics = metadata.config.extract_topics,
                    summary = metadata.config.summarize,
                    "NLP analysis complete"
                );
            }
        }

        let metadata_json = serde_json::to_string(&metadata)?;
        self.s3
            .put_object()
            .bucket(&self.config.storage.bucket)
            .key(&metadata_key)
            .body(ByteStream::from(metadata_json.into_bytes()))
            .content_type("application/json")
            .send()
            .await?;

        tracing::info!(
            job_id = %job_id,
            duration_seconds = duration_seconds,
            "Job completed"
        );

        // Record usage with Control Plane, by the engine and model that produced
        // the transcript (the engine's own provenance if the transcript has none)
        let asr = transcript
            .metadata
            .as_ref()
            .map(|m| m.asr.clone())
            .unwrap_or_else(|| self.asr.provenance());
        if let Err(e) = self
            .control
            .record_usage(
                &metadata.tenant_id,
                job_id,
                duration_seconds,
                &asr,
                None, // processing_time_ms - could track this
                "completed",
            )
            .await
        {
            tracing::warn!(
                job_id = %job_id,
                tenant_id = %metadata.tenant_id,
                error = %e,
                "Failed to record usage with Control Plane"
            );
            // Don't fail the job if usage recording fails
        } else {
            tracing::debug!(
                job_id = %job_id,
                tenant_id = %metadata.tenant_id,
                duration_seconds = duration_seconds,
                "Usage recorded"
            );
        }

        // Send webhook notification if configured
        if let Some(callback_url) = &metadata.config.callback_url {
            self.send_webhook(callback_url, &metadata).await;
        }

        Ok(())
    }

    /// Download audio from S3 or URL
    async fn download_audio(&self, metadata: &JobMetadata) -> anyhow::Result<Vec<u8>> {
        // Check if audio is stored in S3
        if let Some(s3_key) = &metadata.s3_audio_key {
            let response = self
                .s3
                .get_object()
                .bucket(&self.config.storage.bucket)
                .key(s3_key)
                .send()
                .await?;

            let body = response.body.collect().await?;
            return Ok(body.into_bytes().to_vec());
        }

        // Download from media_url
        if let Some(url) = &metadata.job.media_url {
            let response = reqwest::get(url).await?;
            let bytes = response.bytes().await?;
            return Ok(bytes.to_vec());
        }

        Err(anyhow::anyhow!("No audio source available"))
    }

    /// Get job metadata from S3
    async fn get_job_metadata(&self, key: &str) -> anyhow::Result<JobMetadata> {
        let response = self
            .s3
            .get_object()
            .bucket(&self.config.storage.bucket)
            .key(key)
            .send()
            .await?;

        let body = response.body.collect().await?;
        let metadata: JobMetadata = serde_json::from_slice(&body.into_bytes())?;
        Ok(metadata)
    }

    /// Fetch vocabulary phrases from S3
    async fn fetch_vocabulary(&self, vocab_id: &str) -> anyhow::Result<Vec<String>> {
        let key = format!("vocabularies/{}.json", vocab_id);

        let response = self
            .s3
            .get_object()
            .bucket(&self.config.storage.bucket)
            .key(&key)
            .send()
            .await?;

        let body = response.body.collect().await?;
        let metadata: VocabularyMetadata = serde_json::from_slice(&body.into_bytes())?;

        Ok(metadata.vocabulary.phrases)
    }

    /// Send webhook notification
    async fn send_webhook(&self, url: &str, metadata: &JobMetadata) {
        let payload = serde_json::json!({
            "job": {
                "id": metadata.job.id,
                "status": metadata.job.status,
                "created_on": metadata.job.created_on,
                "completed_on": metadata.job.completed_on,
                "type": metadata.job.job_type,
                "duration_seconds": metadata.job.duration_seconds
            }
        });

        match reqwest::Client::new().post(url).json(&payload).send().await {
            Ok(resp) => {
                tracing::debug!(
                    job_id = %metadata.job.id,
                    status = %resp.status(),
                    "Webhook sent"
                );
            }
            Err(e) => {
                tracing::warn!(
                    job_id = %metadata.job.id,
                    error = %e,
                    "Webhook failed"
                );
            }
        }
    }

    /// One-line description of the loaded ASR model(s)
    pub fn model_info(&self) -> String {
        self.asr.model_info()
    }

    /// Graceful shutdown
    pub async fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

/// Load the NLP engine, or log why it is unavailable.
#[cfg(feature = "nlp")]
fn load_nlp_engine(config: &NlpEngineConfig) -> Option<Arc<NlpEngine>> {
    match NlpEngine::new(config) {
        Ok(engine) => Some(Arc::new(engine)),
        Err(e) => {
            tracing::warn!(error = %e, "NLP engine unavailable, jobs will skip NLP analysis");
            None
        }
    }
}
