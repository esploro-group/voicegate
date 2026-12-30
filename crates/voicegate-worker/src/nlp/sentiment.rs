//! Sentiment Analysis
//!
//! Uses DistilBERT fine-tuned on SST-2 for sentiment classification.

use std::path::Path;
use std::sync::Mutex;

use ndarray::{Array2, ArrayViewD};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use super::engine::{load_session, lock_session};
use super::tokenizer::TokenizerWrapper;
use voicegate_common::{SentimentLabel, SentimentResult};

/// Maximum sequence length for sentiment model
const MAX_SEQ_LENGTH: usize = 512;

/// Sentiment analyzer using ONNX model
pub struct SentimentAnalyzer {
    session: Mutex<Session>,
    tokenizer: TokenizerWrapper,
}

impl SentimentAnalyzer {
    /// Create a new sentiment analyzer
    pub fn new(
        environment: &Environment,
        model_path: &Path,
        num_threads: usize,
    ) -> anyhow::Result<Self> {
        let model_file = model_path.join("model.onnx");

        if !model_file.exists() {
            return Err(anyhow::anyhow!(
                "Sentiment model not found at {}. Download with: scripts/download-nlp-models.sh",
                model_file.display()
            ));
        }

        let session = load_session(environment, &model_file, num_threads)?;

        let tokenizer = TokenizerWrapper::from_file(model_path, MAX_SEQ_LENGTH)?;

        Ok(Self { session, tokenizer })
    }

    /// Analyze sentiment of text
    pub fn analyze(&self, text: &str) -> anyhow::Result<SentimentResult> {
        // Tokenize
        let encoding = self.tokenizer.encode(text)?;

        // Prepare inputs
        let input_ids = Array2::from_shape_vec((1, encoding.input_ids.len()), encoding.input_ids)?;
        let attention_mask =
            Array2::from_shape_vec((1, encoding.attention_mask.len()), encoding.attention_mask)?;

        // Run inference
        let mut session = lock_session(&self.session)?;
        let outputs = session.run(ort::inputs![
            "input_ids" => TensorRef::from_array_view(&input_ids)?,
            "attention_mask" => TensorRef::from_array_view(&attention_mask)?,
        ])?;

        // Get logits from output
        let logits = outputs[0].try_extract_array::<f32>()?;

        // Apply softmax and get prediction
        let (label, score) = self.softmax_argmax(&logits);

        Ok(SentimentResult {
            label,
            score,
            monologue_sentiments: None,
        })
    }

    /// Apply softmax and return (label, confidence)
    fn softmax_argmax(&self, logits: &ArrayViewD<f32>) -> (SentimentLabel, f32) {
        // Logits shape: [1, num_classes] where typically num_classes=2 for SST-2
        // Index 0 = negative, Index 1 = positive

        let logits_1d: Vec<f32> = logits.iter().copied().collect();

        // Compute softmax
        let max_logit = logits_1d.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let exp_sum: f32 = logits_1d.iter().map(|&x| (x - max_logit).exp()).sum();
        let probs: Vec<f32> = logits_1d
            .iter()
            .map(|&x| (x - max_logit).exp() / exp_sum)
            .collect();

        // Get prediction
        let (idx, &score) = probs
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or((0, &0.5));

        let label = match idx {
            0 => SentimentLabel::Negative,
            1 => SentimentLabel::Positive,
            _ => SentimentLabel::Neutral,
        };

        // Adjust for neutral (low confidence)
        if score < 0.6 {
            return (SentimentLabel::Neutral, 1.0 - (probs[0] - probs[1]).abs());
        }

        (label, score)
    }
}
