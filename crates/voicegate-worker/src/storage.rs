//! Reads and conditional writes of objects in the S3 bucket
//!
//! More than one worker may write a job's `metadata.json`: the one that transcribes the job,
//! and the ones that try its redaction again. A write through [`put_if_match`] only lands if
//! the object still has the ETag it was read with, so an attempt that takes longer than its
//! claim cannot overwrite a newer result.
//!
//! S3 supports `If-Match` on PutObject. An S3-compatible store that answers `NotImplemented`
//! gets [`PutError::Unsupported`], and the caller decides how to write without it. A store
//! that ignores the header writes unconditionally, as before.

use aws_sdk_s3::Client as S3Client;
use aws_sdk_s3::error::ProvideErrorMetadata;
use aws_sdk_s3::primitives::ByteStream;

/// An object's bytes and the ETag they were read with
#[derive(Debug, Clone)]
pub struct Versioned {
    pub body: Vec<u8>,
    /// `None` if the store sent none: then a write cannot be made conditional on it
    pub etag: Option<String>,
}

/// Why a conditional write did not land
#[derive(Debug, thiserror::Error)]
pub enum PutError {
    /// The object has changed since it was read: another write came first.
    #[error("the object has changed since it was read")]
    PreconditionFailed,
    /// The object no longer exists.
    #[error("the object no longer exists")]
    Missing,
    /// The store does not support conditional writes.
    #[error("the object store does not support conditional writes")]
    Unsupported,
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// Get an object and its ETag, or `None` if it does not exist.
pub async fn get(s3: &S3Client, bucket: &str, key: &str) -> anyhow::Result<Option<Versioned>> {
    let response = s3.get_object().bucket(bucket).key(key).send().await;
    match response {
        Ok(object) => {
            let etag = object.e_tag().map(str::to_string);
            let body = object.body.collect().await?.to_vec();
            Ok(Some(Versioned { body, etag }))
        }
        // Only S3's own answer counts: a 404 from a proxy must not pass for a deleted job.
        Err(e) if e.as_service_error().is_some_and(|e| e.is_no_such_key()) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Store a JSON `body` at `key` only if the object there still has `etag`.
pub async fn put_if_match(
    s3: &S3Client,
    bucket: &str,
    key: &str,
    body: Vec<u8>,
    etag: &str,
) -> Result<(), PutError> {
    let response = s3
        .put_object()
        .bucket(bucket)
        .key(key)
        .if_match(etag)
        .body(ByteStream::from(body))
        .content_type("application/json")
        .send()
        .await;
    let Err(e) = response else {
        return Ok(());
    };
    // As in `get`, only S3's own answer counts. Anything else, such as S3's 409 for a
    // concurrent conditional write, is an error: the caller's attempt can be made again.
    match e.as_service_error().and_then(|e| e.code()) {
        Some("PreconditionFailed") => Err(PutError::PreconditionFailed),
        Some("NoSuchKey") => Err(PutError::Missing),
        Some("NotImplemented") => Err(PutError::Unsupported),
        _ => Err(PutError::Other(e.into())),
    }
}
