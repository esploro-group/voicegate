//! When to try a failed redaction again

use std::time::Duration;

use chrono::{DateTime, Utc};
use redis::{RedisResult, aio::ConnectionManager, cmd};

/// Attempts per job, including the one right after transcription. With [`FIRST_DELAY`],
/// the last one comes at least an hour after the first.
pub(super) const MAX_ATTEMPTS: u32 = 8;
const FIRST_DELAY: Duration = Duration::from_secs(30);

/// How long a claimed job is hidden from other workers: longer than an attempt should take.
/// After that the job is due again, because its worker stopped or could not store the outcome.
const LEASE: Duration = Duration::from_secs(15 * 60);

/// Time to wait after the given number of failed attempts, or `None` after the last one.
/// It doubles each time.
pub(super) fn delay(attempts: u32) -> Option<Duration> {
    (attempts < MAX_ATTEMPTS).then(|| FIRST_DELAY * 2u32.pow(attempts.saturating_sub(1)))
}

/// The jobs whose redaction is pending: a Redis sorted set, scored by the time of the next
/// attempt
#[derive(Clone)]
pub struct RetryQueue {
    redis: ConnectionManager,
    key: String,
}

impl RetryQueue {
    pub fn new(redis: ConnectionManager, key: &str) -> Self {
        Self {
            redis,
            key: key.to_string(),
        }
    }

    /// Set the next attempt for a job that has failed `attempts` times.
    pub async fn schedule(&self, job_id: &str, attempts: u32) -> RedisResult<()> {
        let at = Utc::now() + delay(attempts).unwrap_or_default();
        cmd("ZADD")
            .arg(&self.key)
            .arg(at.timestamp_millis())
            .arg(job_id)
            .query_async(&mut self.redis.clone())
            .await
    }

    /// Take the job that has been due the longest. It stays in the queue until
    /// [`Self::remove`], so that another worker picks it up if this one stops.
    pub async fn claim(&self, now: DateTime<Utc>) -> RedisResult<Option<String>> {
        // One script, so that two workers cannot claim the same job.
        const CLAIM: &str = "\
            local due = redis.call('ZRANGEBYSCORE', KEYS[1], '-inf', ARGV[1], 'LIMIT', 0, 1)[1] \
            if due then redis.call('ZADD', KEYS[1], ARGV[2], due) end \
            return due";
        cmd("EVAL")
            .arg(CLAIM)
            .arg(1)
            .arg(&self.key)
            .arg(now.timestamp_millis())
            .arg((now + LEASE).timestamp_millis())
            .query_async(&mut self.redis.clone())
            .await
    }

    pub async fn remove(&self, job_id: &str) -> RedisResult<()> {
        cmd("ZREM")
            .arg(&self.key)
            .arg(job_id)
            .query_async(&mut self.redis.clone())
            .await
    }
}
