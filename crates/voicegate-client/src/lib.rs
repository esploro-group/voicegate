//! Rust client for the voicegate REST API.
//!
//! This crate is the HTTP surface of a voicegate deployment: submit a
//! transcription job from a URL or a file, list and read jobs, delete a job,
//! fetch a transcript and read account usage. It holds no terminal or
//! configuration code, so the `voicegate` command-line tool and the deskcore
//! desktop apps can both build on it.
//!
//! Every call returns the shared models from [`voicegate_common`], so request
//! and response field names are the ones in `docs/api-specification.yaml`.
//!
//! # Example
//!
//! ```no_run
//! use voicegate_client::{TranscribeOptions, VoicegateClient};
//!
//! # async fn example() -> Result<(), voicegate_client::ClientError> {
//! let client = VoicegateClient::new("https://voicegate.internal", "voicegate_api_key");
//!
//! let options = TranscribeOptions {
//!     language: Some("en".to_string()),
//!     ..TranscribeOptions::default()
//! };
//! let job = client
//!     .submit_url("https://files.internal/call.wav", options)
//!     .await?;
//! let job = client.wait_for_job(&job.id, 2, 600).await?;
//! let transcript = client.get_transcript(&job.id).await?;
//! println!("{}", transcript.to_plain_text());
//! # Ok(())
//! # }
//! ```

mod client;

pub use client::{ClientError, TranscribeOptions, VoicegateClient};
