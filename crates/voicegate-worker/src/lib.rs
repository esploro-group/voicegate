//! Voicegate ASR Worker library
//!
//! The `voicegate-worker` binary is built from these modules; they are a library so that
//! integration tests can drive the ASR engines directly.

pub mod asr;
pub mod audio;
pub mod config;
pub mod metrics;
#[cfg(feature = "nlp")]
pub mod nlp;
pub mod postprocess;
pub mod redaction;
pub mod storage;
pub mod worker;
