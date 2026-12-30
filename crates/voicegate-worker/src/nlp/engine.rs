//! ONNX Runtime Engine
//!
//! Manages ONNX Runtime sessions for NLP models.

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use ort::environment::Environment;
use ort::session::Session;

use super::ner::NerExtractor;
use super::sentiment::SentimentAnalyzer;
use super::summarizer::Summarizer;
use super::topics::TopicExtractor;

/// NLP Engine configuration
#[derive(Debug, Clone)]
pub struct NlpEngineConfig {
    /// Path to model directory
    pub model_dir: String,

    /// Number of threads for ONNX Runtime
    pub num_threads: usize,
}

impl Default for NlpEngineConfig {
    fn default() -> Self {
        Self {
            model_dir: "/models/nlp".to_string(),
            num_threads: 4,
        }
    }
}

/// Central NLP engine managing all ONNX models
///
/// `ort` allows one environment per process, so build this once and share it
/// through an `Arc`. Each session keeps the environment alive.
pub struct NlpEngine {
    sentiment: SentimentAnalyzer,
    ner: NerExtractor,
    topics: TopicExtractor,
    summarizer: Summarizer,
}

impl NlpEngine {
    /// Create a new NLP engine
    ///
    /// Fails if the ONNX Runtime library or any of the models can't be loaded.
    pub fn new(config: &NlpEngineConfig) -> anyhow::Result<Self> {
        // Create ONNX Runtime environment. `ort::init` panics when the library is
        // missing; `ort::init_from` returns an error.
        let environment = ort::init_from(onnxruntime_library())?
            .with_name("voicegate_nlp")
            // On by default in `ort`; nothing may be reported outside the deployment.
            .with_telemetry(false)
            .build()?;

        let model_dir = Path::new(&config.model_dir);

        // Initialize sentiment analyzer
        let sentiment = SentimentAnalyzer::new(
            &environment,
            &model_dir.join("sentiment"),
            config.num_threads,
        )?;

        // Initialize NER extractor
        let ner = NerExtractor::new(&environment, &model_dir.join("ner"), config.num_threads)?;

        // Initialize topic extractor
        let topics =
            TopicExtractor::new(&environment, &model_dir.join("topics"), config.num_threads)?;

        // Initialize summarizer
        let summarizer = Summarizer::new(
            &environment,
            &model_dir.join("summarizer"),
            config.num_threads,
        )?;

        tracing::info!(
            model_dir = %config.model_dir,
            "NLP engine initialized"
        );

        Ok(Self {
            sentiment,
            ner,
            topics,
            summarizer,
        })
    }

    /// Get sentiment analyzer
    pub fn sentiment(&self) -> &SentimentAnalyzer {
        &self.sentiment
    }

    /// Get NER extractor
    pub fn ner(&self) -> &NerExtractor {
        &self.ner
    }

    /// Get topic extractor
    pub fn topics(&self) -> &TopicExtractor {
        &self.topics
    }

    /// Get summarizer
    pub fn summarizer(&self) -> &Summarizer {
        &self.summarizer
    }
}

/// ONNX Runtime library to load: `ORT_DYLIB_PATH`, or the platform's default name
/// (the same lookup `ort` does itself).
fn onnxruntime_library() -> PathBuf {
    std::env::var_os("ORT_DYLIB_PATH")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| format!("{DLL_PREFIX}onnxruntime{DLL_SUFFIX}").into())
}

/// Load an ONNX model.
///
/// `Session::run` takes `&mut self`, so the session sits behind a mutex to let the
/// engine be shared between jobs.
pub(super) fn load_session(
    environment: &Environment,
    model_file: &Path,
    num_threads: usize,
) -> ort::Result<Mutex<Session>> {
    let session = Session::builder(environment)?
        .with_intra_threads(num_threads)?
        .commit_from_file(model_file)?;
    Ok(Mutex::new(session))
}

/// Lock a session for one inference. Its outputs borrow from the returned guard.
pub(super) fn lock_session(session: &Mutex<Session>) -> anyhow::Result<MutexGuard<'_, Session>> {
    session
        .lock()
        .map_err(|_| anyhow::anyhow!("ONNX session unavailable: an earlier inference panicked"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_can_be_shared_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NlpEngine>();
    }

    /// Neither a missing ONNX Runtime library nor missing models may panic.
    #[test]
    fn missing_library_or_models_is_an_error() {
        let model_dir = std::env::temp_dir().join(format!("vg-no-nlp-{}", std::process::id()));
        let config = NlpEngineConfig {
            model_dir: model_dir.display().to_string(),
            ..Default::default()
        };
        assert!(NlpEngine::new(&config).is_err());
    }
}
