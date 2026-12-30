//! Named Entity Recognition
//!
//! Uses BERT-base-NER for extracting named entities.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use ndarray::{Array2, Ix3};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use super::engine::{load_session, lock_session};
use super::tokenizer::TokenizerWrapper;
use voicegate_common::{EntityCounts, EntityType, NamedEntity, NerResult};

/// Maximum sequence length for NER model
const MAX_SEQ_LENGTH: usize = 512;

/// NER label to entity type mapping (BIO scheme)
const LABEL_MAP: &[(&str, Option<EntityType>)] = &[
    ("O", None),
    ("B-PER", Some(EntityType::Person)),
    ("I-PER", Some(EntityType::Person)),
    ("B-ORG", Some(EntityType::Organization)),
    ("I-ORG", Some(EntityType::Organization)),
    ("B-LOC", Some(EntityType::Location)),
    ("I-LOC", Some(EntityType::Location)),
    ("B-MISC", Some(EntityType::Other)),
    ("I-MISC", Some(EntityType::Other)),
];

/// Prediction index to (is_begin, entity_type)
type LabelMap = HashMap<usize, (bool, Option<EntityType>)>;

/// Named Entity Recognition extractor
pub struct NerExtractor {
    session: Mutex<Session>,
    tokenizer: TokenizerWrapper,
    label_map: LabelMap,
}

impl NerExtractor {
    /// Create a new NER extractor
    pub fn new(
        environment: &Environment,
        model_path: &Path,
        num_threads: usize,
    ) -> anyhow::Result<Self> {
        let model_file = model_path.join("model.onnx");

        if !model_file.exists() {
            return Err(anyhow::anyhow!(
                "NER model not found at {}. Download with: scripts/download-nlp-models.sh",
                model_file.display()
            ));
        }

        let session = load_session(environment, &model_file, num_threads)?;

        let tokenizer = TokenizerWrapper::from_file(model_path, MAX_SEQ_LENGTH)?;

        Ok(Self {
            session,
            tokenizer,
            label_map: build_label_map(),
        })
    }

    /// Extract named entities from text
    pub fn extract(&self, text: &str) -> anyhow::Result<NerResult> {
        // Tokenize
        let encoding = self.tokenizer.encode(text)?;

        // Prepare inputs
        let input_ids =
            Array2::from_shape_vec((1, encoding.input_ids.len()), encoding.input_ids.clone())?;
        let attention_mask =
            Array2::from_shape_vec((1, encoding.attention_mask.len()), encoding.attention_mask)?;

        // Run inference
        let mut session = lock_session(&self.session)?;
        let outputs = session.run(ort::inputs![
            "input_ids" => TensorRef::from_array_view(&input_ids)?,
            "attention_mask" => TensorRef::from_array_view(&attention_mask)?,
        ])?;

        // Get logits and convert to predictions
        // Shape: [1, seq_len, num_labels]
        let logits = outputs[0]
            .try_extract_array::<f32>()?
            .into_dimensionality::<Ix3>()?;
        let (_, seq_len, num_labels) = logits.dim();

        // Get argmax predictions
        let mut predictions: Vec<usize> = Vec::with_capacity(seq_len);
        for i in 0..seq_len {
            let mut max_idx = 0;
            let mut max_val = f32::NEG_INFINITY;
            for j in 0..num_labels {
                let val = logits[[0, i, j]];
                if val > max_val {
                    max_val = val;
                    max_idx = j;
                }
            }
            predictions.push(max_idx);
        }

        // Decode entities from predictions
        let entities = Self::decode_entities(&self.label_map, text, &predictions)?;

        // Count entities by type
        let mut counts = EntityCounts::default();
        for entity in &entities {
            match entity.entity_type {
                EntityType::Person => counts.person += 1,
                EntityType::Organization => counts.organization += 1,
                EntityType::Location => counts.location += 1,
                EntityType::DateTime => counts.datetime += 1,
                EntityType::Money => counts.money += 1,
                _ => counts.other += 1,
            }
        }

        Ok(NerResult {
            entities,
            entity_counts: counts,
        })
    }

    /// Decode BIO predictions to entities
    fn decode_entities(
        label_map: &LabelMap,
        text: &str,
        predictions: &[usize],
    ) -> anyhow::Result<Vec<NamedEntity>> {
        let mut entities: Vec<NamedEntity> = Vec::new();
        let mut current_entity: Option<(String, EntityType, usize, usize)> = None;

        // Simple word-level alignment (proper subword alignment would need tokenizer offsets)
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut char_offset = 0;

        for (word_idx, word) in words.iter().enumerate() {
            // Skip if we've run out of predictions
            if word_idx + 1 >= predictions.len() {
                break;
            }

            let pred_idx = predictions[word_idx + 1]; // +1 to skip [CLS] token
            let (is_begin, entity_type) = label_map.get(&pred_idx).unwrap_or(&(false, None));

            let word_start = text[char_offset..]
                .find(word)
                .map(|i| i + char_offset)
                .unwrap_or(char_offset);
            let word_end = word_start + word.len();

            match (entity_type, *is_begin) {
                (Some(etype), true) => {
                    // Start of new entity - save current if exists
                    if let Some((entity_text, entity_type, start, end)) = current_entity.take() {
                        entities.push(NamedEntity {
                            text: entity_text,
                            entity_type,
                            score: 0.9, // Simplified confidence
                            ts: None,
                            end_ts: None,
                            char_start: start,
                            char_end: end,
                        });
                    }
                    current_entity = Some((word.to_string(), *etype, word_start, word_end));
                }
                (Some(etype), false) => {
                    // Continuation of entity
                    if let Some((ref mut entity_text, ref mut current_type, start, ref mut end)) =
                        current_entity
                    {
                        if *current_type == *etype {
                            entity_text.push(' ');
                            entity_text.push_str(word);
                            *end = word_end;
                        } else {
                            // Type mismatch - save current and start new
                            entities.push(NamedEntity {
                                text: entity_text.clone(),
                                entity_type: *current_type,
                                score: 0.9,
                                ts: None,
                                end_ts: None,
                                char_start: start,
                                char_end: *end,
                            });
                            current_entity = Some((word.to_string(), *etype, word_start, word_end));
                        }
                    } else {
                        // No current entity, treat as begin
                        current_entity = Some((word.to_string(), *etype, word_start, word_end));
                    }
                }
                (None, _) => {
                    // Outside entity - save current if exists
                    if let Some((entity_text, entity_type, start, end)) = current_entity.take() {
                        entities.push(NamedEntity {
                            text: entity_text,
                            entity_type,
                            score: 0.9,
                            ts: None,
                            end_ts: None,
                            char_start: start,
                            char_end: end,
                        });
                    }
                }
            }

            char_offset = word_end;
        }

        // Don't forget last entity
        if let Some((entity_text, entity_type, start, end)) = current_entity {
            entities.push(NamedEntity {
                text: entity_text,
                entity_type,
                score: 0.9,
                ts: None,
                end_ts: None,
                char_start: start,
                char_end: end,
            });
        }

        Ok(entities)
    }
}

/// Build the prediction index to label mapping
fn build_label_map() -> LabelMap {
    LABEL_MAP
        .iter()
        .enumerate()
        .map(|(idx, (label, entity_type))| {
            let is_begin = label.starts_with("B-");
            (idx, (is_begin, *entity_type))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const O: usize = 0;
    const B_PER: usize = 1;
    const I_PER: usize = 2;
    const I_ORG: usize = 4;

    /// Decode one label per word, adding the [CLS] and [SEP] predictions.
    fn decode(text: &str, labels: &[usize]) -> Vec<(String, EntityType, usize, usize)> {
        let predictions = [&[O], labels, &[O]].concat();
        NerExtractor::decode_entities(&build_label_map(), text, &predictions)
            .unwrap()
            .into_iter()
            .map(|e| (e.text, e.entity_type, e.char_start, e.char_end))
            .collect()
    }

    #[test]
    fn joins_words_of_one_entity() {
        assert_eq!(
            decode("call Jane Example today", &[O, B_PER, I_PER, O]),
            [("Jane Example".to_string(), EntityType::Person, 5, 17)]
        );
    }

    #[test]
    fn type_change_without_begin_label_starts_a_new_entity() {
        assert_eq!(
            decode("Jane Example Testbank", &[B_PER, I_PER, I_ORG]),
            [
                ("Jane Example".to_string(), EntityType::Person, 0, 12),
                ("Testbank".to_string(), EntityType::Organization, 13, 21),
            ]
        );
    }
}
