//! NLP Analysis Module
//!
//! Provides sentiment analysis, named entity recognition, topic extraction,
//! and summarization using ONNX models.

#[cfg(feature = "nlp")]
mod engine;
#[cfg(feature = "nlp")]
mod ner;
#[cfg(feature = "nlp")]
mod sentiment;
#[cfg(feature = "nlp")]
mod summarizer;
#[cfg(feature = "nlp")]
mod tokenizer;
#[cfg(feature = "nlp")]
mod topics;

#[cfg(feature = "nlp")]
pub use engine::{NlpEngine, NlpEngineConfig};

use voicegate_common::{JobConfig, NlpResults, Transcript};

/// NLP processor configuration
#[derive(Debug, Clone)]
pub struct NlpProcessorConfig {
    pub extract_sentiment: bool,
    pub extract_entities: bool,
    pub extract_topics: bool,
    pub summarize: bool,
    pub summary_max_words: usize,
}

impl From<&JobConfig> for NlpProcessorConfig {
    fn from(config: &JobConfig) -> Self {
        Self {
            extract_sentiment: config.extract_sentiment,
            extract_entities: config.extract_entities,
            extract_topics: config.extract_topics,
            summarize: config.summarize,
            summary_max_words: config.summary_max_words,
        }
    }
}

/// Transcript NLP processor
///
/// Orchestrates NLP analysis on transcripts.
pub struct TranscriptNlpProcessor {
    config: NlpProcessorConfig,
    #[cfg(feature = "nlp")]
    engine: std::sync::Arc<NlpEngine>,
}

impl TranscriptNlpProcessor {
    /// Create a new NLP processor
    #[cfg(feature = "nlp")]
    pub fn new(engine: std::sync::Arc<NlpEngine>, config: &NlpProcessorConfig) -> Self {
        Self {
            config: config.clone(),
            engine,
        }
    }

    /// Create a new NLP processor (stub when NLP feature is disabled)
    #[cfg(not(feature = "nlp"))]
    pub fn new(config: &NlpProcessorConfig) -> Self {
        Self {
            config: config.clone(),
        }
    }

    /// Process a transcript and extract NLP features
    #[cfg(feature = "nlp")]
    pub fn process(&self, transcript: &Transcript, job_id: &str) -> NlpResults {
        let mut results = NlpResults::new(job_id);

        // Extract plain text from transcript
        let text = self.transcript_to_text(transcript);

        if text.is_empty() {
            return results;
        }

        // Run sentiment analysis
        if self.config.extract_sentiment {
            match self.engine.sentiment().analyze(&text) {
                Ok(sentiment) => {
                    results.sentiment = Some(sentiment);
                    tracing::debug!(job_id = %job_id, "Sentiment analysis complete");
                }
                Err(e) => {
                    tracing::warn!(job_id = %job_id, error = %e, "Sentiment analysis failed");
                }
            }
        }

        // Run NER
        if self.config.extract_entities {
            match self.engine.ner().extract(&text) {
                Ok(entities) => {
                    results.entities = Some(entities);
                    tracing::debug!(job_id = %job_id, "Entity extraction complete");
                }
                Err(e) => {
                    tracing::warn!(job_id = %job_id, error = %e, "Entity extraction failed");
                }
            }
        }

        // Run topic extraction
        if self.config.extract_topics {
            match self.engine.topics().extract(&text) {
                Ok(topics) => {
                    results.topics = Some(topics);
                    tracing::debug!(job_id = %job_id, "Topic extraction complete");
                }
                Err(e) => {
                    tracing::warn!(job_id = %job_id, error = %e, "Topic extraction failed");
                }
            }
        }

        // Run summarization
        if self.config.summarize {
            match self
                .engine
                .summarizer()
                .summarize(&text, self.config.summary_max_words)
            {
                Ok(summary) => {
                    results.summary = Some(summary);
                    tracing::debug!(job_id = %job_id, "Summarization complete");
                }
                Err(e) => {
                    tracing::warn!(job_id = %job_id, error = %e, "Summarization failed");
                }
            }
        }

        results
    }

    /// Process a transcript (stub when NLP feature is disabled)
    #[cfg(not(feature = "nlp"))]
    pub fn process(&self, _transcript: &Transcript, job_id: &str) -> NlpResults {
        tracing::warn!(job_id = %job_id, "NLP features requested but not compiled in");
        NlpResults::new(job_id)
    }

    /// Convert transcript to plain text
    fn transcript_to_text(&self, transcript: &Transcript) -> String {
        transcript
            .monologues
            .iter()
            .map(|m| {
                m.elements
                    .iter()
                    .filter_map(|e| {
                        if e.element_type == voicegate_common::ElementType::Text {
                            Some(e.value.as_str())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}
