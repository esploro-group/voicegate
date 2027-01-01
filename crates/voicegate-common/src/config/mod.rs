//! Configuration management

use serde::{Deserialize, Serialize};

/// Application configuration
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    /// Server configuration
    pub server: ServerConfig,

    /// S3 storage configuration
    pub storage: StorageConfig,

    /// Redis configuration
    pub redis: RedisConfig,

    /// ASR configuration
    pub asr: AsrConfig,

    /// Transcript redaction
    #[serde(default)]
    pub redaction: RedactionConfig,
}

/// Server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    /// Host to bind to
    #[serde(default = "default_host")]
    pub host: String,

    /// Port to listen on
    #[serde(default = "default_port")]
    pub port: u16,

    /// Maximum request body size (bytes)
    #[serde(default = "default_max_body_size")]
    pub max_body_size: usize,

    /// Request timeout (seconds)
    #[serde(default = "default_timeout")]
    pub timeout_seconds: u64,
}

fn default_host() -> String {
    "0.0.0.0".to_string()
}

fn default_port() -> u16 {
    8080
}

fn default_max_body_size() -> usize {
    2 * 1024 * 1024 * 1024 // 2GB
}

fn default_timeout() -> u64 {
    300 // 5 minutes
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            max_body_size: default_max_body_size(),
            timeout_seconds: default_timeout(),
        }
    }
}

/// S3 storage configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    /// S3 bucket name
    pub bucket: String,

    /// S3 region
    #[serde(default = "default_region")]
    pub region: String,

    /// S3 endpoint (for S3-compatible storage)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<String>,

    /// Use path-style addressing
    #[serde(default)]
    pub path_style: bool,
}

fn default_region() -> String {
    "us-east-1".to_string()
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            bucket: "voicegate-data".to_string(),
            region: default_region(),
            endpoint: None,
            path_style: false,
        }
    }
}

/// Redis configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RedisConfig {
    /// Redis connection URL
    #[serde(default = "default_redis_url")]
    pub url: String,

    /// Connection pool size
    #[serde(default = "default_pool_size")]
    pub pool_size: u32,
}

fn default_redis_url() -> String {
    "redis://127.0.0.1:6379".to_string()
}

fn default_pool_size() -> u32 {
    10
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            url: default_redis_url(),
            pool_size: default_pool_size(),
        }
    }
}

/// Transcript redaction configuration (`[redaction]`)
///
/// The worker and the API must agree: the worker creates redacted transcripts, and the API
/// refuses to serve an original while redaction is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactionConfig {
    /// Base URL of the firm's regulus control plane. Redaction is on when this is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub regulus_url: Option<String>,

    /// Time limit for redacting one transcript
    #[serde(default = "default_redaction_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_redaction_timeout_ms() -> u64 {
    10_000
}

impl RedactionConfig {
    pub fn enabled(&self) -> bool {
        self.regulus_url.is_some()
    }
}

impl Default for RedactionConfig {
    fn default() -> Self {
        Self {
            regulus_url: None,
            timeout_ms: default_redaction_timeout_ms(),
        }
    }
}

/// Which ASR engine the worker runs.
///
/// The worker builds exactly the engine named here. It never switches to another
/// engine when the configured one cannot start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AsrEngineKind {
    /// tinyasr: CPU-only INT4 Zipformer models (the default).
    #[default]
    Tinyasr,
    /// whisper.cpp through whisper-rs (needs the worker's `whisper` cargo feature).
    Whisper,
}

impl AsrEngineKind {
    /// The name used in config files and environment variables.
    pub fn as_str(self) -> &'static str {
        match self {
            AsrEngineKind::Tinyasr => "tinyasr",
            AsrEngineKind::Whisper => "whisper",
        }
    }
}

impl std::str::FromStr for AsrEngineKind {
    type Err = ConfigError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tinyasr" => Ok(AsrEngineKind::Tinyasr),
            "whisper" => Ok(AsrEngineKind::Whisper),
            other => Err(ConfigError::InvalidEngine(other.to_string())),
        }
    }
}

/// Configuration errors
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    /// An ASR engine name that is neither `tinyasr` nor `whisper`
    #[error("unknown ASR engine {0:?}: expected \"tinyasr\" or \"whisper\"")]
    InvalidEngine(String),

    /// An empty tinyasr language list
    #[error("VOICEGATE_TINYASR_LANGUAGES is set but names no language")]
    EmptyLanguages,

    /// A variable whose value cannot be parsed (for example a non-numeric port)
    #[error("{0} has an invalid value {1:?}")]
    InvalidValue(&'static str, String),
}

impl AppConfig {
    /// Apply every `VOICEGATE_*` override from the process environment.
    ///
    /// Services start from defaults (or a config file) and then read these, so a
    /// container or Kubernetes pod is configured by environment alone.
    pub fn apply_env_overrides(&mut self) -> Result<(), ConfigError> {
        self.apply_overrides_from(|key| std::env::var(key).ok())
    }

    /// Apply overrides read through `get` (a lookup by variable name).
    ///
    /// Unset or empty variables leave the value as it is.
    pub fn apply_overrides_from(
        &mut self,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<(), ConfigError> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(host) = get("VOICEGATE_HOST") {
            self.server.host = host;
        }
        if let Some(port) = get("VOICEGATE_PORT") {
            self.server.port = port
                .parse()
                .map_err(|_| ConfigError::InvalidValue("VOICEGATE_PORT", port))?;
        }
        if let Some(url) = get("VOICEGATE_REDIS_URL") {
            self.redis.url = url;
        }
        if let Some(bucket) = get("VOICEGATE_S3_BUCKET") {
            self.storage.bucket = bucket;
        }
        if let Some(region) = get("VOICEGATE_S3_REGION") {
            self.storage.region = region;
        }
        if let Some(endpoint) = get("VOICEGATE_S3_ENDPOINT") {
            self.storage.endpoint = Some(endpoint);
        }
        if let Some(v) = get("VOICEGATE_S3_PATH_STYLE") {
            self.storage.path_style =
                matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes");
        }
        if let Some(url) = get("VOICEGATE_REGULUS_URL") {
            self.redaction.regulus_url = Some(url);
        }
        if let Some(ms) = get("VOICEGATE_REGULUS_TIMEOUT_MS") {
            self.redaction.timeout_ms = ms
                .parse()
                .map_err(|_| ConfigError::InvalidValue("VOICEGATE_REGULUS_TIMEOUT_MS", ms))?;
        }
        let lookup = |key: &str| get(key);
        self.asr.apply_overrides_from(lookup)
    }
}

/// Environment variable that selects the ASR engine (`tinyasr` or `whisper`).
pub const ENV_ASR_ENGINE: &str = "VOICEGATE_ASR_ENGINE";
/// Environment variable that sets the tinyasr model directory.
pub const ENV_TINYASR_MODEL_DIR: &str = "VOICEGATE_TINYASR_MODEL_DIR";
/// Environment variable that sets the tinyasr languages (comma-separated).
pub const ENV_TINYASR_LANGUAGES: &str = "VOICEGATE_TINYASR_LANGUAGES";
/// Environment variable that sets the Whisper model path.
pub const ENV_WHISPER_MODEL_PATH: &str = "VOICEGATE_MODEL_PATH";

/// ASR configuration (`[asr]`)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AsrConfig {
    /// ASR engine: `tinyasr` (default) or `whisper`
    #[serde(default)]
    pub engine: AsrEngineKind,

    /// Path to the Whisper model (used only when `engine = "whisper"`)
    #[serde(default = "default_whisper_model_path")]
    pub model_path: String,

    /// Model tier (fast, standard, premium)
    #[serde(default = "default_model_tier")]
    pub model_tier: String,

    /// Use GPU acceleration (Whisper only; tinyasr always runs on the CPU)
    #[serde(default = "default_use_gpu")]
    pub use_gpu: bool,

    /// Number of worker threads (tinyasr uses this many threads per transcription)
    #[serde(default = "default_workers")]
    pub workers: usize,

    /// tinyasr settings (`[asr.tinyasr]`)
    #[serde(default)]
    pub tinyasr: TinyAsrConfig,
}

/// tinyasr settings (`[asr.tinyasr]`)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TinyAsrConfig {
    /// Directory holding the files written by `scripts/fetch-models.sh`
    #[serde(default = "default_tinyasr_model_dir")]
    pub model_dir: String,

    /// Languages to load, as language codes (`["en"]`, `["en", "de"]`).
    /// `["auto"]` loads every model in `model_dir` and picks the language of
    /// each job with tinylid.
    #[serde(default = "default_tinyasr_languages")]
    pub languages: Vec<String>,
}

fn default_whisper_model_path() -> String {
    "/models/whisper-large-v3-turbo".to_string()
}

fn default_tinyasr_model_dir() -> String {
    "/models/tinyasr".to_string()
}

fn default_tinyasr_languages() -> Vec<String> {
    vec!["en".to_string()]
}

fn default_model_tier() -> String {
    "standard".to_string()
}

fn default_use_gpu() -> bool {
    true
}

fn default_workers() -> usize {
    4
}

impl Default for TinyAsrConfig {
    fn default() -> Self {
        Self {
            model_dir: default_tinyasr_model_dir(),
            languages: default_tinyasr_languages(),
        }
    }
}

impl TinyAsrConfig {
    /// True when the languages are `["auto"]`: detect each job's language with tinylid.
    pub fn is_auto(&self) -> bool {
        self.languages
            .iter()
            .any(|l| l.eq_ignore_ascii_case("auto"))
    }
}

/// Split a comma-separated language list, dropping empty items.
pub fn parse_language_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

impl AsrConfig {
    /// Apply the `VOICEGATE_*` ASR environment overrides from the process environment.
    pub fn apply_env_overrides(&mut self) -> Result<(), ConfigError> {
        self.apply_overrides_from(|key| std::env::var(key).ok())
    }

    /// Apply ASR overrides read through `get` (a lookup by variable name).
    ///
    /// Unset or empty variables leave the value as it is. An unknown engine name
    /// is an error, so a typo never selects an engine nobody asked for.
    pub fn apply_overrides_from(
        &mut self,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<(), ConfigError> {
        let get = |key: &str| get(key).filter(|v| !v.trim().is_empty());
        if let Some(engine) = get(ENV_ASR_ENGINE) {
            self.engine = engine.parse()?;
        }
        if let Some(dir) = get(ENV_TINYASR_MODEL_DIR) {
            self.tinyasr.model_dir = dir.trim().to_string();
        }
        if let Some(langs) = get(ENV_TINYASR_LANGUAGES) {
            let langs = parse_language_list(&langs);
            if langs.is_empty() {
                return Err(ConfigError::EmptyLanguages);
            }
            self.tinyasr.languages = langs;
        }
        if let Some(path) = get(ENV_WHISPER_MODEL_PATH) {
            self.model_path = path.trim().to_string();
        }
        Ok(())
    }
}

impl Default for AsrConfig {
    fn default() -> Self {
        Self {
            engine: AsrEngineKind::default(),
            model_path: default_whisper_model_path(),
            model_tier: default_model_tier(),
            use_gpu: default_use_gpu(),
            workers: default_workers(),
            tinyasr: TinyAsrConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_select_tinyasr_english() {
        let asr = AsrConfig::default();
        assert_eq!(asr.engine, AsrEngineKind::Tinyasr);
        assert_eq!(asr.tinyasr.model_dir, "/models/tinyasr");
        assert_eq!(asr.tinyasr.languages, vec!["en".to_string()]);
        assert!(!asr.tinyasr.is_auto());
    }

    #[test]
    fn engine_names_parse() {
        assert_eq!("tinyasr".parse(), Ok(AsrEngineKind::Tinyasr));
        assert_eq!(" Whisper ".parse(), Ok(AsrEngineKind::Whisper));
        assert_eq!(
            "vosk".parse::<AsrEngineKind>(),
            Err(ConfigError::InvalidEngine("vosk".to_string()))
        );
    }

    #[test]
    fn env_overrides_apply() {
        let mut asr = AsrConfig::default();
        asr.apply_overrides_from(env(&[
            (ENV_ASR_ENGINE, "whisper"),
            (ENV_TINYASR_MODEL_DIR, "/srv/models"),
            (ENV_TINYASR_LANGUAGES, "en, de,,fr"),
            (ENV_WHISPER_MODEL_PATH, "/m/ggml.bin"),
        ]))
        .unwrap();
        assert_eq!(asr.engine, AsrEngineKind::Whisper);
        assert_eq!(asr.tinyasr.model_dir, "/srv/models");
        assert_eq!(asr.tinyasr.languages, vec!["en", "de", "fr"]);
        assert_eq!(asr.model_path, "/m/ggml.bin");
    }

    #[test]
    fn empty_env_values_change_nothing() {
        let mut asr = AsrConfig::default();
        asr.apply_overrides_from(env(&[(ENV_ASR_ENGINE, ""), (ENV_TINYASR_MODEL_DIR, " ")]))
            .unwrap();
        assert_eq!(asr.engine, AsrEngineKind::Tinyasr);
        assert_eq!(asr.tinyasr.model_dir, "/models/tinyasr");
    }

    #[test]
    fn bad_env_values_are_errors() {
        let mut asr = AsrConfig::default();
        assert!(
            asr.apply_overrides_from(env(&[(ENV_ASR_ENGINE, "tinyasrr")]))
                .is_err()
        );
        assert_eq!(asr.engine, AsrEngineKind::Tinyasr);
        assert_eq!(
            asr.apply_overrides_from(env(&[(ENV_TINYASR_LANGUAGES, " , ")])),
            Err(ConfigError::EmptyLanguages)
        );
    }

    #[test]
    fn auto_language() {
        let mut asr = AsrConfig::default();
        asr.apply_overrides_from(env(&[(ENV_TINYASR_LANGUAGES, "auto")]))
            .unwrap();
        assert!(asr.tinyasr.is_auto());
    }

    #[test]
    fn asr_section_deserializes_with_defaults() {
        let asr: AsrConfig =
            serde_json::from_str(r#"{"engine":"tinyasr","tinyasr":{"languages":["de"]}}"#).unwrap();
        assert_eq!(asr.tinyasr.languages, vec!["de"]);
        assert_eq!(asr.tinyasr.model_dir, "/models/tinyasr");
        assert_eq!(asr.model_path, "/models/whisper-large-v3-turbo");

        let old: AsrConfig = serde_json::from_str(r#"{"model_path":"/m/ggml.bin"}"#).unwrap();
        assert_eq!(old.engine, AsrEngineKind::Tinyasr);
        assert_eq!(old.model_path, "/m/ggml.bin");
    }
}

#[cfg(test)]
mod env_override_tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn service_overrides_apply() {
        let env: HashMap<&str, &str> = [
            ("VOICEGATE_REDIS_URL", "redis://redis:6379"),
            ("VOICEGATE_S3_BUCKET", "calls"),
            ("VOICEGATE_S3_ENDPOINT", "http://s3:7070"),
            ("VOICEGATE_S3_PATH_STYLE", "true"),
            ("VOICEGATE_PORT", "9000"),
            ("VOICEGATE_ASR_ENGINE", "tinyasr"),
            ("VOICEGATE_REGULUS_URL", "http://regulus:8787"),
            ("VOICEGATE_REGULUS_TIMEOUT_MS", "500"),
        ]
        .into_iter()
        .collect();
        let mut c = AppConfig::default();
        assert!(!c.redaction.enabled());
        c.apply_overrides_from(|k| env.get(k).map(|v| v.to_string()))
            .unwrap();
        assert_eq!(c.redis.url, "redis://redis:6379");
        assert_eq!(c.storage.bucket, "calls");
        assert_eq!(c.storage.endpoint.as_deref(), Some("http://s3:7070"));
        assert!(c.storage.path_style);
        assert_eq!(c.server.port, 9000);
        assert!(c.redaction.enabled());
        assert_eq!(c.redaction.timeout_ms, 500);
    }

    #[test]
    fn bad_port_is_an_error() {
        let mut c = AppConfig::default();
        let r = c.apply_overrides_from(|k| (k == "VOICEGATE_PORT").then(|| "x".to_string()));
        assert!(matches!(r, Err(ConfigError::InvalidValue(..))));
    }
}
