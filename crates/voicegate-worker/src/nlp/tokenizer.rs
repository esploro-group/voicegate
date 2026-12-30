//! Tokenizer wrapper
//!
//! Wraps HuggingFace tokenizers for use with ONNX models.

use std::path::Path;
use tokenizers::Tokenizer;

/// Wrapper around HuggingFace tokenizer
pub struct TokenizerWrapper {
    tokenizer: Tokenizer,
    max_length: usize,
}

impl TokenizerWrapper {
    /// Load tokenizer from file
    pub fn from_file(path: &Path, max_length: usize) -> anyhow::Result<Self> {
        let tokenizer_path = path.join("tokenizer.json");
        let tokenizer = Tokenizer::from_file(&tokenizer_path)
            .map_err(|e| anyhow::anyhow!("Failed to load tokenizer: {}", e))?;

        Ok(Self {
            tokenizer,
            max_length,
        })
    }

    /// Encode text to token IDs
    pub fn encode(&self, text: &str) -> anyhow::Result<TokenizerOutput> {
        let encoding = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| anyhow::anyhow!("Tokenization failed: {}", e))?;

        let mut input_ids: Vec<i64> = encoding.get_ids().iter().map(|&id| id as i64).collect();
        let mut attention_mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|&m| m as i64)
            .collect();

        // Truncate if needed
        if input_ids.len() > self.max_length {
            input_ids.truncate(self.max_length);
            attention_mask.truncate(self.max_length);
        }

        // Pad if needed
        let pad_len = self.max_length - input_ids.len();
        if pad_len > 0 {
            input_ids.extend(vec![0i64; pad_len]);
            attention_mask.extend(vec![0i64; pad_len]);
        }

        Ok(TokenizerOutput {
            input_ids,
            attention_mask,
        })
    }
}

/// Output from tokenization
#[derive(Debug, Clone)]
pub struct TokenizerOutput {
    pub input_ids: Vec<i64>,
    pub attention_mask: Vec<i64>,
}
