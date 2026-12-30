//! Application state shared across handlers

use std::sync::Arc;

use anyhow::Result;
use aws_sdk_s3::Client as S3Client;
use redis::aio::ConnectionManager;
use sled::Db;

use voicegate_common::{AppConfig, ControlPlaneClient};

/// Shared application state
#[derive(Clone)]
pub struct AppState {
    /// Application configuration
    pub config: AppConfig,

    /// S3 client for storage
    pub s3: S3Client,

    /// Redis connection for queue and cache
    pub redis: ConnectionManager,

    /// Local sled database for caching
    #[allow(dead_code)] // opened at startup, not read yet (as in the worker)
    pub cache: Arc<Db>,

    /// Control Plane client for auth and usage tracking
    pub control: ControlPlaneClient,
}

impl AppState {
    pub async fn new(config: AppConfig) -> Result<Self> {
        // Initialize S3 client
        let aws_config = aws_config::load_defaults(aws_config::BehaviorVersion::latest()).await;
        let s3 = S3Client::new(&aws_config);

        // Initialize Redis connection
        let redis_client = redis::Client::open(config.redis.url.as_str())?;
        let redis = ConnectionManager::new(redis_client).await?;

        // Initialize local sled cache
        let cache = Arc::new(sled::open("/tmp/voicegate-cache")?);

        // Initialize Control Plane client
        let control_url = std::env::var("VOICEGATE_CONTROL_PLANE_URL")
            .unwrap_or_else(|_| "http://localhost:8081".to_string());
        let internal_secret = std::env::var("VOICEGATE_INTERNAL_SECRET")
            .unwrap_or_else(|_| "dev-internal-secret".to_string());
        let control = ControlPlaneClient::new(&control_url, &internal_secret);

        Ok(Self {
            config,
            s3,
            redis,
            cache,
            control,
        })
    }
}
