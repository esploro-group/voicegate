//! Topic Extraction
//!
//! Uses sentence embeddings with KeyBERT-style keyword extraction.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use ndarray::{Array2, Ix3};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;
use unicode_segmentation::UnicodeSegmentation;

use super::engine::{load_session, lock_session};
use super::tokenizer::TokenizerWrapper;
use voicegate_common::{Keyword, Topic, TopicResult};

/// Maximum sequence length for embedding model
const MAX_SEQ_LENGTH: usize = 384;

/// Number of keywords to extract
const TOP_K_KEYWORDS: usize = 10;

/// Topic extractor using sentence embeddings
pub struct TopicExtractor {
    session: Mutex<Session>,
    tokenizer: TokenizerWrapper,
}

impl TopicExtractor {
    /// Create a new topic extractor
    pub fn new(
        environment: &Environment,
        model_path: &Path,
        num_threads: usize,
    ) -> anyhow::Result<Self> {
        let model_file = model_path.join("model.onnx");

        if !model_file.exists() {
            return Err(anyhow::anyhow!(
                "Topic model not found at {}. Download with: scripts/download-nlp-models.sh",
                model_file.display()
            ));
        }

        let session = load_session(environment, &model_file, num_threads)?;

        let tokenizer = TokenizerWrapper::from_file(model_path, MAX_SEQ_LENGTH)?;

        Ok(Self { session, tokenizer })
    }

    /// Extract topics and keywords from text
    pub fn extract(&self, text: &str) -> anyhow::Result<TopicResult> {
        // Get document embedding
        let doc_embedding = self.embed_text(text)?;

        // Extract candidate keywords (n-grams)
        let candidates = self.extract_candidates(text);

        // Embed candidates and compute similarity
        let mut keyword_scores: Vec<(String, f32)> = Vec::new();

        for candidate in &candidates {
            if let Ok(candidate_embedding) = self.embed_text(candidate) {
                let similarity = self.cosine_similarity(&doc_embedding, &candidate_embedding);
                keyword_scores.push((candidate.clone(), similarity));
            }
        }

        // Sort by similarity and take top-k
        keyword_scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        keyword_scores.truncate(TOP_K_KEYWORDS);

        // Convert to keywords
        let keywords: Vec<Keyword> = keyword_scores
            .iter()
            .map(|(text, score)| Keyword {
                text: text.clone(),
                score: *score,
            })
            .collect();

        // Group keywords into topics (simple clustering by similarity)
        let topics = self.cluster_keywords(&keywords);

        Ok(TopicResult { topics, keywords })
    }

    /// Embed text using the sentence transformer
    fn embed_text(&self, text: &str) -> anyhow::Result<Vec<f32>> {
        let encoding = self.tokenizer.encode(text)?;

        let input_ids = Array2::from_shape_vec((1, encoding.input_ids.len()), encoding.input_ids)?;
        let attention_mask = Array2::from_shape_vec(
            (1, encoding.attention_mask.len()),
            encoding.attention_mask.clone(),
        )?;

        let mut session = lock_session(&self.session)?;
        let outputs = session.run(ort::inputs![
            "input_ids" => TensorRef::from_array_view(&input_ids)?,
            "attention_mask" => TensorRef::from_array_view(&attention_mask)?,
        ])?;

        // Get sentence embedding (mean pooling over token embeddings)
        // Shape: [1, seq_len, hidden_size]
        let embeddings = outputs[0]
            .try_extract_array::<f32>()?
            .into_dimensionality::<Ix3>()?;
        let (_, seq_len, hidden_size) = embeddings.dim();

        // Mean pooling with attention mask
        let mut pooled = vec![0.0f32; hidden_size];
        let mut count = 0.0f32;

        for i in 0..seq_len {
            let mask = encoding.attention_mask[i] as f32;
            for j in 0..hidden_size {
                pooled[j] += embeddings[[0, i, j]] * mask;
            }
            count += mask;
        }

        if count > 0.0 {
            for v in &mut pooled {
                *v /= count;
            }
        }

        Ok(pooled)
    }

    /// Extract candidate keywords (uni/bi/trigrams)
    fn extract_candidates(&self, text: &str) -> Vec<String> {
        let mut candidates: Vec<String> = Vec::new();
        let words: Vec<&str> = text.unicode_words().collect();

        // Stopwords to filter
        let stopwords: std::collections::HashSet<&str> = [
            "the", "a", "an", "and", "or", "but", "in", "on", "at", "to", "for", "of", "with",
            "by", "from", "up", "about", "into", "through", "during", "is", "are", "was", "were",
            "be", "been", "being", "have", "has", "had", "do", "does", "did", "will", "would",
            "could", "should", "may", "might", "must", "shall", "can", "this", "that", "these",
            "those", "it", "its", "i", "you", "he", "she", "they", "we", "my", "your", "his",
            "her", "their", "our", "what", "which", "who", "whom", "how", "when", "where", "why",
            "so", "um", "uh", "like", "just", "really", "very", "well",
        ]
        .iter()
        .copied()
        .collect();

        // Unigrams
        for word in &words {
            let lower = word.to_lowercase();
            if lower.len() >= 3 && !stopwords.contains(lower.as_str()) {
                candidates.push(lower);
            }
        }

        // Bigrams
        for window in words.windows(2) {
            let bigram = window.join(" ").to_lowercase();
            let first = window[0].to_lowercase();
            let second = window[1].to_lowercase();

            // Skip if both are stopwords
            if !stopwords.contains(first.as_str()) || !stopwords.contains(second.as_str()) {
                candidates.push(bigram);
            }
        }

        // Trigrams
        for window in words.windows(3) {
            let trigram = window.join(" ").to_lowercase();
            candidates.push(trigram);
        }

        // Deduplicate
        candidates.sort();
        candidates.dedup();

        candidates
    }

    /// Compute cosine similarity between two vectors
    fn cosine_similarity(&self, a: &[f32], b: &[f32]) -> f32 {
        let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
        let norm_a: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        let norm_b: f32 = b.iter().map(|x| x * x).sum::<f32>().sqrt();

        if norm_a > 0.0 && norm_b > 0.0 {
            dot / (norm_a * norm_b)
        } else {
            0.0
        }
    }

    /// Cluster keywords into topics
    fn cluster_keywords(&self, keywords: &[Keyword]) -> Vec<Topic> {
        // Simple approach: group by first word for now
        // A more sophisticated approach would use actual clustering

        let mut topic_groups: HashMap<String, Vec<String>> = HashMap::new();

        for keyword in keywords {
            let first_word = keyword
                .text
                .split_whitespace()
                .next()
                .unwrap_or(&keyword.text);
            topic_groups
                .entry(first_word.to_string())
                .or_default()
                .push(keyword.text.clone());
        }

        // Convert to topics
        topic_groups
            .into_iter()
            .take(5) // Max 5 topics
            .map(|(label, kws)| {
                let avg_score = keywords
                    .iter()
                    .filter(|k| kws.contains(&k.text))
                    .map(|k| k.score)
                    .sum::<f32>()
                    / kws.len().max(1) as f32;

                Topic {
                    label: label.clone(),
                    score: avg_score,
                    keywords: kws,
                }
            })
            .collect()
    }
}
