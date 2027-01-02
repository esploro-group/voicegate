//! Transcript redaction (`transcript.redacted.json`)
//!
//! The worker sends a transcript to a [`Redactor`] in sentence-sized segments and maps the
//! result back onto the transcript's elements. After a failure there is no redacted
//! transcript, and the job is `pending` until the next attempt ([`RetryQueue`]) or, after
//! the last one, `failed`. The original is never stored or served in its place.

mod regulus;
mod retry;
#[cfg(test)]
pub(crate) mod stub;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::future::Future;
use std::ops::Range;

use aws_sdk_s3::Client as S3Client;
use aws_sdk_s3::primitives::ByteStream;
use sha2::{Digest, Sha256};
use voicegate_common::{
    AuditRef, Element, ElementType, JobMetadata, RedactionRecord, RedactionStatus, Transcript,
};

pub use regulus::{Regulus, RegulusClient};
pub use retry::RetryQueue;

/// A sentence-sized piece of one monologue
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// Index of the monologue
    pub monologue: usize,
    /// Indexes of the elements the text was built from
    pub elements: Range<usize>,
    /// The element values, joined without a separator
    pub text: String,
}

/// A segment after redaction
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactedSegment {
    pub parts: Vec<Part>,
}

/// Part of a redacted segment, in text order
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    /// Text that was left as it is
    Kept(String),
    /// Text that was removed, with the name of the pattern that matched it
    Redacted { pattern: String },
}

/// What a [`Redactor`] returns
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redaction {
    /// The redacted segments, in the order and number of the request
    pub segments: Vec<RedactedSegment>,
    /// Number of matches by pattern name
    pub redactions: BTreeMap<String, usize>,
    /// Where the redactor recorded it, if it did
    pub audit: Option<AuditRef>,
}

/// A transcript after redaction
#[derive(Debug, Clone)]
pub struct RedactedTranscript {
    pub transcript: Transcript,
    /// Number of matches by pattern name
    pub redactions: BTreeMap<String, usize>,
    pub audit: Option<AuditRef>,
}

/// Why a transcript could not be redacted. Messages never contain transcript text: they
/// are shown on the job.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RedactError {
    #[error("regulus could not be reached")]
    Unreachable,
    #[error("regulus timed out")]
    Timeout,
    #[error("regulus answered with status {0}")]
    Status(u16),
    #[error("regulus did not allow the request")]
    NotAllowed,
    #[error("regulus returned an invalid response")]
    InvalidResponse,
    #[error("expected {expected} redacted texts, got {actual}")]
    WrongLength { expected: usize, actual: usize },
    #[error("the redacted text does not match the transcript")]
    Mismatch,
    #[error("the redacted transcript could not be stored")]
    Storage,
    #[error("the stored original is missing or has changed")]
    OriginalChanged,
}

/// Removes personal data from transcript segments
pub trait Redactor: Sync {
    /// Redact `segments`. The result has the same order and length.
    fn redact(
        &self,
        segments: &[Segment],
    ) -> impl Future<Output = Result<Redaction, RedactError>> + Send;
}

/// The transcript that reviewers, and anything derived for them, may use: the original when
/// redaction is off, the redacted one when it is on, and nothing if that failed.
pub async fn readable_transcript<'a>(
    s3: &S3Client,
    bucket: &str,
    metadata: &mut JobMetadata,
    original: &'a Transcript,
    redactor: Option<&impl Redactor>,
) -> Option<Cow<'a, Transcript>> {
    match redactor {
        Some(redactor) => redact_job(s3, bucket, metadata, original, redactor)
            .await
            .map(Cow::Owned),
        None => Some(Cow::Borrowed(original)),
    }
}

/// Redact `transcript`, store the result next to the original and record the outcome in
/// `metadata`. Returns the redacted transcript only when it was stored.
async fn redact_job(
    s3: &S3Client,
    bucket: &str,
    metadata: &mut JobMetadata,
    transcript: &Transcript,
    redactor: &impl Redactor,
) -> Option<Transcript> {
    let result = match redact_transcript(transcript, redactor).await {
        Ok(redacted) => store(s3, bucket, &metadata.job.id, &redacted.transcript)
            .await
            .map(|sha256| (redacted, sha256)),
        Err(e) => Err(e),
    };
    match result {
        Ok((redacted, sha256)) => {
            metadata.job.redaction = Some(RedactionStatus::Completed);
            metadata.job.redaction_detail = None;
            metadata.job.redaction_record = Some(RedactionRecord {
                redactions: redacted.redactions,
                audit: redacted.audit,
                sha256,
            });
            Some(redacted.transcript)
        }
        Err(e) => {
            record_failure(metadata, &e);
            None
        }
    }
}

/// Count a failed attempt. The job stays `pending` while there are attempts left.
pub fn record_failure(metadata: &mut JobMetadata, error: &RedactError) {
    metadata.redaction_attempts += 1;
    let status = match retry::delay(metadata.redaction_attempts) {
        Some(_) => RedactionStatus::Pending,
        None => RedactionStatus::Failed,
    };
    tracing::warn!(
        job_id = %metadata.job.id,
        attempt = metadata.redaction_attempts,
        ?status,
        %error,
        "Transcript not redacted"
    );
    metadata.job.redaction = Some(status);
    metadata.job.redaction_detail = Some(error.to_string());
}

/// Hex SHA-256, as recorded for stored transcripts
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Returns the SHA-256 of the stored bytes.
async fn store(
    s3: &S3Client,
    bucket: &str,
    job_id: &str,
    redacted: &Transcript,
) -> Result<String, RedactError> {
    let body = serde_json::to_vec(redacted).map_err(|_| RedactError::Storage)?;
    let sha256 = sha256(&body);
    s3.put_object()
        .bucket(bucket)
        .key(format!("jobs/{job_id}/transcript.redacted.json"))
        .body(ByteStream::from(body))
        .content_type("application/json")
        .send()
        .await
        .map_err(|_| RedactError::Storage)?;
    Ok(sha256)
}

/// Return a copy of `transcript` in which every element that overlaps a redacted span reads
/// `[REDACTED:<pattern>]`. Nothing else about an element changes.
pub async fn redact_transcript(
    transcript: &Transcript,
    redactor: &impl Redactor,
) -> Result<RedactedTranscript, RedactError> {
    let segments = segments(transcript);
    let mut result = transcript.clone();
    if segments.is_empty() {
        return Ok(RedactedTranscript {
            transcript: result,
            redactions: BTreeMap::new(),
            audit: None,
        });
    }

    let Redaction {
        segments: redacted,
        redactions,
        audit,
    } = redactor.redact(&segments).await?;
    if redacted.len() != segments.len() {
        return Err(RedactError::WrongLength {
            expected: segments.len(),
            actual: redacted.len(),
        });
    }

    for (segment, redacted) in segments.iter().zip(&redacted) {
        let spans = redacted_spans(&segment.text, &redacted.parts).ok_or(RedactError::Mismatch)?;
        let mut end = 0;
        for element in &mut result.monologues[segment.monologue].elements[segment.elements.clone()]
        {
            let start = end;
            end += element.value.len();
            if let Some((_, pattern)) = spans
                .iter()
                .find(|(span, _)| start < span.end && span.start < end)
            {
                element.value = format!("[REDACTED:{pattern}]");
            }
        }
    }
    Ok(RedactedTranscript {
        transcript: result,
        redactions,
        audit,
    })
}

/// Split each monologue after its sentences.
fn segments(transcript: &Transcript) -> Vec<Segment> {
    let mut segments = Vec::new();
    for (monologue, m) in transcript.monologues.iter().enumerate() {
        let mut start = 0;
        for i in 0..m.elements.len() {
            if ends_sentence(&m.elements, i) {
                segments.push(Segment {
                    monologue,
                    elements: start..i + 1,
                    text: m.elements[start..=i]
                        .iter()
                        .map(|e| e.value.as_str())
                        .collect(),
                });
                start = i + 1;
            }
        }
    }
    segments
}

/// A full stop inside an email address or an amount is followed directly by more text.
fn ends_sentence(elements: &[Element], i: usize) -> bool {
    let Some(next) = elements.get(i + 1) else {
        return true;
    };
    elements[i].element_type == ElementType::Punct
        && matches!(elements[i].value.as_str(), "." | "?" | "!")
        && next.value.starts_with(char::is_whitespace)
}

/// Find the byte ranges of `original` that were redacted, or `None` if `parts` cannot come
/// from it.
///
/// Redactors report no offsets, so the kept text is matched against the original. When it
/// fits in more than one place ("5 5 5" with one 5 removed), the range covers every
/// possibility: it is better to redact a neighbouring word than to miss part of a number.
fn redacted_spans<'a>(original: &str, parts: &'a [Part]) -> Option<Vec<(Range<usize>, &'a str)>> {
    // kept[i] is the text before patterns[i]; the last entry is the text after all of them.
    let mut kept = vec![String::new()];
    let mut patterns = Vec::new();
    for part in parts {
        match part {
            Part::Kept(text) => kept.last_mut()?.push_str(text),
            Part::Redacted { pattern } => {
                patterns.push(pattern.as_str());
                kept.push(String::new());
            }
        }
    }
    let Some((suffix, rest)) = kept.split_last().filter(|_| !patterns.is_empty()) else {
        return (kept[0] == original).then(Vec::new);
    };
    let (prefix, middle) = rest.split_first()?;
    let inner = original.strip_prefix(prefix.as_str())?;
    let inner_end = prefix.len() + inner.strip_suffix(suffix.as_str())?.len();

    // Earliest end of the kept text before each span. A span holds at least one character.
    let mut starts = vec![prefix.len()];
    for text in middle {
        let from = after_one_char(original, *starts.last()?)?;
        starts.push(from + original.get(from..inner_end)?.find(text.as_str())? + text.len());
    }
    // Latest start of the kept text after each span, from the last span to the first.
    let mut ends = vec![inner_end];
    for text in middle.iter().rev() {
        let (to, _) = original[..*ends.last()?].char_indices().next_back()?;
        ends.push(original.get(prefix.len()..to)?.rfind(text.as_str())? + prefix.len());
    }
    ends.reverse();

    starts
        .into_iter()
        .zip(ends)
        .zip(patterns)
        .map(|((start, end), pattern)| (start < end).then_some((start..end, pattern)))
        .collect()
}

fn after_one_char(text: &str, at: usize) -> Option<usize> {
    Some(at + text[at..].chars().next()?.len_utf8())
}
