//! Transcript models (matches the Rev.ai transcript JSON shape)

use rkyv::{Archive, Deserialize, Serialize};
use serde::{Deserialize as SerdeDeserialize, Serialize as SerdeSerialize};

/// Transcript response (matches the Rev.ai transcript JSON shape)
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize)]
pub struct Transcript {
    pub monologues: Vec<Monologue>,

    /// Detected language code (set when auto-detection is used)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detected_language: Option<String>,

    /// How the transcript was produced (engine, model and model hashes)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<TranscriptMetadata>,
}

/// Metadata recorded with each transcript
#[derive(
    Debug, Clone, PartialEq, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize,
)]
pub struct TranscriptMetadata {
    /// The ASR engine and model that produced the transcript
    pub asr: AsrProvenance,
}

/// Which engine and model produced a transcript, so the ledger can show it
#[derive(
    Debug, Clone, PartialEq, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize,
)]
pub struct AsrProvenance {
    /// Engine name: `tinyasr` or `whisper`
    pub engine: String,

    /// Engine build, e.g. the tinyasr source commit and its model format version
    pub engine_version: String,

    /// Model identifier, e.g. `TelegramMessenger/TinyASR/models/en-ru-uk.tzf.gz`
    pub model_id: String,

    /// Hugging Face commit the model was downloaded at, when known
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_revision: Option<String>,

    /// SHA-256 of the model file as published (for tinyasr, the `.tzf.gz` on Hugging Face)
    pub model_sha256: String,

    /// SHA-256 of the model file the engine loaded (for tinyasr, the unpacked `.tzf`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded_sha256: Option<String>,

    /// Language the audio was transcribed in
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,

    /// Where the language came from: `job`, `config` or `tinylid`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_source: Option<String>,

    /// tinylid probability for the detected language, when it was detected
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language_probability: Option<f32>,
}

impl Transcript {
    /// Create an empty transcript
    pub fn new() -> Self {
        Self {
            monologues: vec![],
            detected_language: None,
            metadata: None,
        }
    }

    /// Set the detected language
    pub fn with_detected_language(mut self, language: Option<String>) -> Self {
        self.detected_language = language;
        self
    }

    /// Record which engine and model produced the transcript
    pub fn with_provenance(mut self, asr: AsrProvenance) -> Self {
        self.metadata = Some(TranscriptMetadata { asr });
        self
    }

    /// Keep elements overlapping [from, to) without clipping their timestamps.
    pub fn retain_window(&mut self, from: f64, to: f64) {
        self.monologues.retain_mut(|monologue| {
            // The ASR engines emit spaces and punctuation without timestamps.
            // Keep them with the preceding word, trimming a dangling separator.
            let mut keep = false;
            monologue.elements.retain(|element| {
                match (element.ts, element.end_ts) {
                    (Some(start), Some(end)) => keep = start < to && end > from,
                    (None, None) if element.element_type == ElementType::Punct => {}
                    _ => keep = false,
                }
                keep
            });
            while monologue
                .elements
                .last()
                .is_some_and(|e| e.element_type == ElementType::Punct && e.value.trim().is_empty())
            {
                monologue.elements.pop();
            }
            !monologue.elements.is_empty()
        });
    }

    /// Convert transcript to plain text
    pub fn to_plain_text(&self) -> String {
        let mut result = String::new();
        let mut current_speaker: Option<u32> = None;

        for monologue in &self.monologues {
            if current_speaker != Some(monologue.speaker) {
                if !result.is_empty() {
                    result.push_str("\n\n");
                }
                result.push_str(&format!("Speaker {}: ", monologue.speaker));
                current_speaker = Some(monologue.speaker);
            }

            for element in &monologue.elements {
                result.push_str(&element.value);
            }
        }

        result
    }

    /// Convert transcript to SRT format
    pub fn to_srt(&self) -> String {
        let mut result = String::new();
        let mut index = 1;

        for monologue in &self.monologues {
            let mut current_segment = Vec::new();
            let mut segment_start: Option<f64> = None;
            let mut segment_end: Option<f64> = None;

            for element in &monologue.elements {
                match element.element_type {
                    ElementType::Text => {
                        if segment_start.is_none() {
                            segment_start = element.ts;
                        }
                        segment_end = element.end_ts;
                        current_segment.push(element.value.clone());
                    }
                    ElementType::Punct => {
                        current_segment.push(element.value.clone());

                        // End segment on sentence-ending punctuation
                        if element.value == "." || element.value == "?" || element.value == "!" {
                            if let (Some(start), Some(end)) = (segment_start, segment_end) {
                                let text: String = current_segment.join("");
                                result.push_str(&format!(
                                    "{}\n{} --> {}\n{}\n\n",
                                    index,
                                    format_srt_timestamp(start),
                                    format_srt_timestamp(end),
                                    text.trim()
                                ));
                                index += 1;
                            }
                            current_segment.clear();
                            segment_start = None;
                            segment_end = None;
                        }
                    }
                }
            }

            // Flush remaining segment
            if !current_segment.is_empty()
                && let (Some(start), Some(end)) = (segment_start, segment_end)
            {
                let text: String = current_segment.join("");
                result.push_str(&format!(
                    "{}\n{} --> {}\n{}\n\n",
                    index,
                    format_srt_timestamp(start),
                    format_srt_timestamp(end),
                    text.trim()
                ));
                index += 1;
            }
        }

        result
    }

    /// Convert transcript to VTT format
    pub fn to_vtt(&self) -> String {
        let mut result = String::from("WEBVTT\n\n");
        result.push_str(&self.to_srt().replace(",", "."));
        result
    }
}

impl Default for Transcript {
    fn default() -> Self {
        Self::new()
    }
}

/// Format seconds to SRT timestamp (HH:MM:SS,mmm)
fn format_srt_timestamp(seconds: f64) -> String {
    let total_ms = (seconds * 1000.0) as u64;
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let total_mins = total_secs / 60;
    let mins = total_mins % 60;
    let hours = total_mins / 60;

    format!("{:02}:{:02}:{:02},{:03}", hours, mins, secs, ms)
}

/// A monologue is a continuous speech segment by a single speaker
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize)]
pub struct Monologue {
    /// Speaker index (0-based)
    pub speaker: u32,

    /// Elements in this monologue
    pub elements: Vec<Element>,
}

impl Monologue {
    pub fn new(speaker: u32) -> Self {
        Self {
            speaker,
            elements: vec![],
        }
    }

    pub fn add_word(&mut self, value: &str, ts: f64, end_ts: f64, confidence: f64) {
        self.elements.push(Element {
            element_type: ElementType::Text,
            value: value.to_string(),
            ts: Some(ts),
            end_ts: Some(end_ts),
            confidence: Some(confidence),
        });
    }

    pub fn add_punctuation(&mut self, value: &str) {
        self.elements.push(Element {
            element_type: ElementType::Punct,
            value: value.to_string(),
            ts: None,
            end_ts: None,
            confidence: None,
        });
    }
}

/// Element type
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    SerdeSerialize,
    SerdeDeserialize,
    Archive,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ElementType {
    Text,
    Punct,
}

/// A transcript element (word or punctuation)
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize, Archive, Serialize, Deserialize)]
pub struct Element {
    /// Element type
    #[serde(rename = "type")]
    pub element_type: ElementType,

    /// Text content
    pub value: String,

    /// Start timestamp in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ts: Option<f64>,

    /// End timestamp in seconds
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_ts: Option<f64>,

    /// Confidence score (0.0 - 1.0)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
}

/// Streaming transcript message
#[derive(Debug, Clone, SerdeSerialize, SerdeDeserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StreamMessage {
    /// Connection established
    Connected { id: String },
    /// Partial (interim) transcript
    Partial {
        ts: f64,
        end_ts: f64,
        elements: Vec<Element>,
    },
    /// Final transcript segment
    Final {
        ts: f64,
        end_ts: f64,
        elements: Vec<Element>,
        #[serde(skip_serializing_if = "Option::is_none")]
        detected_language: Option<String>,
    },
    /// Error occurred
    Error { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_srt_timestamp() {
        assert_eq!(format_srt_timestamp(0.0), "00:00:00,000");
        assert_eq!(format_srt_timestamp(1.5), "00:00:01,500");
        assert_eq!(format_srt_timestamp(65.123), "00:01:05,123");
        assert_eq!(format_srt_timestamp(3661.999), "01:01:01,999");
    }

    #[test]
    fn test_transcript_to_plain_text() {
        let mut transcript = Transcript::new();
        let mut monologue = Monologue::new(0);
        monologue.add_word("Hello", 0.0, 0.5, 0.98);
        monologue.add_punctuation(" ");
        monologue.add_word("world", 0.6, 1.0, 0.95);
        monologue.add_punctuation(".");
        transcript.monologues.push(monologue);

        let text = transcript.to_plain_text();
        assert_eq!(text, "Speaker 0: Hello world.");
    }

    fn provenance() -> AsrProvenance {
        AsrProvenance {
            engine: "tinyasr".to_string(),
            engine_version: "tinyasr c2e03f2 (format 10)".to_string(),
            model_id: "TelegramMessenger/TinyASR/models/en-ru-uk.tzf.gz".to_string(),
            model_revision: Some("0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239".to_string()),
            model_sha256: "ab".repeat(32),
            loaded_sha256: None,
            language: Some("en".to_string()),
            language_source: Some("config".to_string()),
            language_probability: None,
        }
    }

    #[test]
    fn test_metadata_round_trip() {
        let transcript = Transcript::new().with_provenance(provenance());
        let json = serde_json::to_value(&transcript).unwrap();
        assert_eq!(json["metadata"]["asr"]["engine"], "tinyasr");
        assert_eq!(
            json["metadata"]["asr"]["model_revision"],
            "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239"
        );
        assert!(json["metadata"]["asr"].get("loaded_sha256").is_none());
        let back: Transcript = serde_json::from_value(json).unwrap();
        assert_eq!(back.metadata, transcript.metadata);
    }

    #[test]
    fn test_transcript_without_metadata_still_parses() {
        let t: Transcript = serde_json::from_str(r#"{"monologues":[]}"#).unwrap();
        assert!(t.metadata.is_none());
        let json = serde_json::to_string(&t).unwrap();
        assert!(!json.contains("metadata"));
    }
}
