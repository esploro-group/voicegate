# Voicegate System Architecture

Rust-based, distributed architecture for the voicegate transcription pipeline, deployed inside a firm's own cloud tenancy.

This document describes the pipeline as it exists today: API gateway, control plane, job routing and the GPU and CPU ASR workers. [PLAN.md](PLAN.md) describes what changes around it: a cloud-neutral object store with WORM backends, the hash-chained ledger, retention and legal hold, capture connectors and OIDC identity. Where this document says S3, read "the configured object store".

## Design Principles

1. **S3-First Storage** - No PostgreSQL, simple operations
2. **GPU/CPU Split** - GPUs only for inference; batch work can run on CPU
3. **Zero-Copy Messaging** - rkyv for internal communication
4. **Embedded Databases** - SQLite/DuckDB for control plane
5. **Local State** - sled on each node for fast access

---

## System Overview

```
┌─────────────────────────────────────────────────────────────────────────┐
│                              Load Balancer                               │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                           API Gateway Layer                              │
│  ┌──────────────┐  ┌──────────────┐  ┌──────────────┐                   │
│  │  API Gateway │  │  API Gateway │  │  API Gateway │                   │
│  │  (Axum)      │  │  (Axum)      │  │  (Axum)      │                   │
│  │  + sled      │  │  + sled      │  │  + sled      │                   │
│  └──────────────┘  └──────────────┘  └──────────────┘                   │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
                          async-nng (rkyv serialization)
                                    │
                                    ▼
┌─────────────────────────────────────────────────────────────────────────┐
│                           Control Plane                                  │
│  ┌──────────────────────┐  ┌──────────────────────┐                     │
│  │  Control Plane Node  │  │    Job Router        │                     │
│  │  (SQLite + DuckDB)   │  │    (Redis Queue)     │                     │
│  └──────────────────────┘  └──────────────────────┘                     │
└─────────────────────────────────────────────────────────────────────────┘
                                    │
                          async-nng (rkyv serialization)
                                    │
            ┌───────────────────────┴───────────────────────┐
            ▼                                               ▼
┌───────────────────────────────┐       ┌───────────────────────────────┐
│      GPU Worker Pool          │       │      CPU Worker Pool          │
│  ┌─────────┐  ┌─────────┐     │       │  ┌─────────┐  ┌─────────┐     │
│  │ Worker  │  │ Worker  │     │       │  │ Worker  │  │ Worker  │     │
│  │ A100    │  │ A100    │     │       │  │ 16-core │  │ 16-core │     │
│  │ CUDA    │  │ CUDA    │     │       │  │ AVX2    │  │ AVX2    │     │
│  └─────────┘  └─────────┘     │       │  └─────────┘  └─────────┘     │
└───────────────────────────────┘       └───────────────────────────────┘
            │                                               │
            └───────────────────────┬───────────────────────┘
                                    ▼
                        ┌───────────────────────┐
                        │          S3           │
                        │  (Audio, Transcripts) │
                        └───────────────────────┘
```

---

## Node Types

### API Gateway Node

**Purpose**: Handle HTTP/WebSocket requests, authentication, routing

| Spec | Value |
|------|-------|
| vCPU | 2 |
| RAM | 4 GB |
| Storage | 20 GB SSD |

**Rust Stack**:
```toml
[dependencies]
axum = "0.8"
tokio = { version = "1", features = ["full"] }
tokio-tungstenite = "0.24"
tower = "0.5"
tower-http = "0.6"
sled = "0.34"
jsonwebtoken = "9"
tracing = "0.1"
```

**Responsibilities**:
- REST API endpoints (jobs, transcripts, vocabularies)
- WebSocket streaming connections
- Bearer token authentication
- Rate limiting (via sled counters)
- Request routing to Job Router

### Control Plane Node

**Purpose**: Tenant management, usage records (audio seconds and job counts per tenant, engine and model), analytics

| Spec | Value |
|------|-------|
| vCPU | 4 |
| RAM | 8 GB |
| Storage | 100 GB SSD |

**Rust Stack**:
```toml
[dependencies]
rusqlite = "0.32"
duckdb = "1.0"
tokio-cron-scheduler = "0.13"
metrics = "0.24"
```

**SQLite Tables**:
```sql
-- Tenant registry
CREATE TABLE tenants (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    api_key_hash TEXT NOT NULL,
    created_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP
);

-- Rate limit configuration
CREATE TABLE rate_limits (
    tenant_id TEXT PRIMARY KEY,
    requests_per_minute INTEGER DEFAULT 60,
    concurrent_streams INTEGER DEFAULT 10
);

-- Feature flags
CREATE TABLE features (
    tenant_id TEXT,
    feature TEXT,
    enabled BOOLEAN DEFAULT FALSE,
    PRIMARY KEY (tenant_id, feature)
);
```

**DuckDB for Analytics**:
```sql
-- Query usage from S3 Parquet files
SELECT
    tenant_id,
    DATE_TRUNC('day', created_at) as day,
    SUM(duration_seconds) / 60 as minutes,
    COUNT(*) as job_count
FROM read_parquet('s3://voicegate-analytics/usage/*.parquet')
GROUP BY 1, 2
ORDER BY 1, 2;
```

### Job Router Node

**Purpose**: Queue management, worker assignment

| Spec | Value |
|------|-------|
| vCPU | 2 |
| RAM | 4 GB |
| Storage | 20 GB SSD |

**Rust Stack**:
```toml
[dependencies]
redis = "0.27"
nng = "1.0"  # or async-nng
rkyv = "0.8"
```

**Job Routing Logic**:
```rust
use rkyv::{Archive, Deserialize, Serialize};

#[derive(Archive, Serialize, Deserialize)]
pub struct TranscriptionJob {
    pub job_id: String,
    pub tenant_id: String,
    pub audio_s3_key: String,
    pub priority: Priority,
    pub config: JobConfig,
}

#[derive(Archive, Serialize, Deserialize)]
pub enum Priority {
    Realtime,  // → GPU pool
    High,      // → GPU pool
    Standard,  // → GPU if available, else CPU
    Low,       // → CPU pool
    Batch,     // → CPU spot instances
}

impl JobRouter {
    pub fn select_pool(&self, job: &TranscriptionJob) -> WorkerPool {
        match job.priority {
            Priority::Realtime | Priority::High => WorkerPool::GPU,
            Priority::Standard => {
                if self.gpu_queue_depth() < 100 {
                    WorkerPool::GPU
                } else {
                    WorkerPool::CPU
                }
            }
            Priority::Low | Priority::Batch => WorkerPool::CPU,
        }
    }
}
```

### ASR Worker Node (GPU)

**Purpose**: Real-time and high-priority transcription

| Spec | Value |
|------|-------|
| vCPU | 8 |
| RAM | 32 GB |
| GPU | NVIDIA A100 (40GB) |

**Rust Stack**:
```toml
[dependencies]
whisper-rs = "0.13"
symphonia = "0.5"
sled = "0.34"
nng = "1.0"
rkyv = "0.8"
tokio = { version = "1", features = ["full"] }
```

**Worker Implementation**:
```rust
use whisper_rs::{WhisperContext, WhisperContextParameters, FullParams, SamplingStrategy};

pub struct GpuWorker {
    whisper_ctx: WhisperContext,
    sled_db: sled::Db,
    nng_socket: nng::Socket,
}

impl GpuWorker {
    pub fn new(model_path: &str) -> Result<Self> {
        let params = WhisperContextParameters::default();
        let whisper_ctx = WhisperContext::new_with_params(model_path, params)?;

        Ok(Self {
            whisper_ctx,
            sled_db: sled::open("/var/voicegate/worker.sled")?,
            nng_socket: /* setup nng */,
        })
    }

    pub async fn process_job(&self, job: &TranscriptionJob) -> Result<Transcript> {
        // Download audio from S3
        let audio_data = self.download_audio(&job.audio_s3_key).await?;

        // Decode to PCM
        let samples = self.decode_audio(&audio_data)?;

        // Transcribe
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some(&job.config.language));
        params.set_print_progress(false);

        let mut state = self.whisper_ctx.create_state()?;
        state.full(params, &samples)?;

        // Build transcript
        let transcript = self.build_transcript(&state)?;

        // Upload to S3
        self.upload_transcript(&job.job_id, &transcript).await?;

        Ok(transcript)
    }
}
```

### ASR Worker Node (CPU)

**Purpose**: Batch and low-priority transcription

| Spec | Value |
|------|-------|
| vCPU | 16 |
| RAM | 32 GB |
| GPU | None |

Same code as GPU worker, but whisper-rs uses CPU inference.

**Performance**:
- Distil-Whisper: ~3-5x realtime (1 min audio = 3-5 min processing)
- Whisper Large V3 Turbo: ~8-10x realtime
- Acceptable for batch, not for streaming

---

## Open Source ASR Models

The worker's `model_tier` setting selects one of three model profiles. They trade accuracy against speed and GPU memory. The WER figures below are published figures for the base models, not measurements of voicegate.

### `fast`: Distil-Whisper Large V3

| Attribute | Value |
|-----------|-------|
| Parameters | 756M |
| WER (clean) | 5.6% |
| WER (noisy) | 21.3% |
| Speed | 6x faster than Whisper Large |
| VRAM | ~4 GB |
| Languages | English only |

**Suited to**: High volume and batch processing on CPU or small GPUs

### `standard`: Whisper Large V3 Turbo

| Attribute | Value |
|-----------|-------|
| Parameters | 809M |
| WER (clean) | 4% |
| Speed | 6x faster than Large V3 |
| VRAM | ~6 GB |
| Languages | 58+ |

**Suited to**: General purpose, multilingual, streaming

### `premium`: Canary Qwen 2.5B / IBM Granite 8B

| Model | WER (clean) | WER (noisy) | VRAM | Strength |
|-------|-------------|-------------|------|----------|
| Canary Qwen 2.5B | 5.63% | ~15% | ~8 GB | High accuracy at moderate VRAM |
| IBM Granite 8B | ~7% | 15.7% | ~16 GB | Noise resilience |

**Suited to**: Highest accuracy requirements, noisy environments such as trading floors

---

## Accuracy Improvement Strategy

### Phase 1: Model Selection (MVP)

Each deployment selects a model profile, trading accuracy against speed and GPU memory:

```rust
pub enum ModelTier {
    Fast,      // Distil-Whisper - fastest, lowest VRAM
    Standard,  // Whisper Turbo - balanced
    Premium,   // Canary/Granite - best accuracy
}
```

### Phase 2: Fine-Tuning

Fine-tune models on domain-specific data (financial vocabulary, instrument names, desk jargon) to reduce WER:

```rust
// Firm-specific fine-tuned models
pub struct FineTunedModel {
    pub base_model: ModelTier,
    pub tenant_id: String,
    pub training_hours: u32,
    pub domain: String,  // "trading_desk", "advice", "contact_centre"
}
```

**Implementation**: LoRA fine-tuning on the firm's own audio, inside its tenancy, only with the firm's opt-in and after redaction (see the regllm integration in [PLAN.md](PLAN.md)).

### Phase 3: Multi-Model Ensemble

Run multiple models and merge results for best accuracy:

```rust
impl AsrEngine {
    /// Run two models and merge by confidence scores
    pub async fn ensemble_transcribe(&self, audio: &AudioSource) -> Transcript {
        let (t1, t2) = tokio::join!(
            self.whisper_turbo.transcribe(audio),
            self.canary.transcribe(audio)
        );

        // Merge word-by-word using confidence scores
        self.merge_by_confidence(t1, t2)
    }

    fn merge_by_confidence(&self, t1: Transcript, t2: Transcript) -> Transcript {
        // Align transcripts by timestamp
        // For each word, pick the one with higher confidence
        // Handle disagreements with voting or LLM arbitration
    }
}
```

### Phase 4: Audio Preprocessing

```rust
pub struct AudioPreprocessor {
    vad: SileroVad,           // Voice Activity Detection
    normalizer: AudioNorm,     // Level normalization
    resampler: Resampler,      // Convert to 16kHz
}

impl AudioPreprocessor {
    pub fn preprocess(&self, audio: &[f32]) -> Vec<f32> {
        // 1. Resample to 16kHz (Whisper's training rate)
        let resampled = self.resampler.resample(audio, 16000);

        // 2. Normalize audio levels
        let normalized = self.normalizer.normalize(&resampled);

        // 3. VAD to find speech segments (skip silence)
        let segments = self.vad.detect_speech(&normalized);

        // Note: Avoid aggressive denoising - can hurt accuracy
        // Only denoise if model was trained on denoised audio

        normalized
    }
}
```

### Accuracy Targets

These are engineering targets, not measured results. Any published figure must come from a reproducible evaluation on a stated dataset.

| Phase | Clean WER | Noisy WER |
|-------|-----------|-----------|
| 1 Model selection | ~5% | ~10% |
| 2 Fine-tuning | ~4% | ~8% |
| 3 Ensemble | ~3% | ~6% |
| 4 Preprocessing | <3% | <5% |

---

## Data Flow

### Async Transcription

```
1. Client → API Gateway: POST /jobs {media_url, config}
2. API Gateway → S3: Store job metadata
3. API Gateway → Redis: Enqueue job
4. Job Router → Worker: Assign via async-nng
5. Worker → S3: Download audio
6. Worker: Transcribe with Whisper
7. Worker → S3: Upload transcript
8. Worker → Redis: Update status
9. (Optional) API Gateway → Client: Webhook notification
10. Client → API Gateway: GET /jobs/{id}/transcript
11. API Gateway → S3: Fetch transcript
12. API Gateway → Client: Return transcript
```

### Streaming Transcription

```
1. Client → API Gateway: WebSocket connect
2. API Gateway → Job Router: Request GPU worker
3. Job Router → GPU Worker: Assign via async-nng
4. Client → API Gateway → Worker: Audio chunks (real-time)
5. Worker: Incremental transcription
6. Worker → API Gateway → Client: Partial results
7. Client: WebSocket close
8. Worker → S3: Store final transcript
```

---

## Storage Architecture

### S3 Layout

```
s3://voicegate-data/
├── jobs/
│   └── {tenant_id}/
│       └── {job_id}/
│           ├── metadata.json    # Job config, status
│           ├── input.{ext}      # Original audio
│           ├── transcript.json  # JSON transcript
│           ├── transcript.redacted.json  # Redacted transcript, if redaction is on
│           └── transcript.txt   # Plain text
├── vocabularies/
│   └── {tenant_id}/
│       └── {vocab_id}.json
├── accounts/
│   └── {tenant_id}.json
└── analytics/
    └── usage/
        └── {date}.parquet       # Usage data for DuckDB
```

### sled (Per-Node Local Storage)

Each node maintains local state in sled:

**API Gateway sled**:
```rust
// Rate limit counters (TTL via background cleanup)
sled.insert(
    format!("ratelimit:{}:{}", tenant_id, minute).as_bytes(),
    request_count.to_le_bytes()
)?;

// Session cache
sled.insert(
    format!("session:{}", session_id).as_bytes(),
    rkyv::to_bytes(&session_data)?
)?;
```

**Worker sled**:
```rust
// In-flight jobs (for crash recovery)
sled.insert(
    format!("inflight:{}", job_id).as_bytes(),
    rkyv::to_bytes(&job_state)?
)?;

// Model metadata cache
sled.insert(
    b"model:distil-whisper-v3",
    rkyv::to_bytes(&model_info)?
)?;
```

---

## Inter-Node Communication

### async-nng Patterns

**PUSH/PULL for Job Distribution**:
```rust
// Job Router (PUSH)
let socket = nng::Socket::new(nng::Protocol::Push0)?;
socket.dial("tcp://worker-pool:5555")?;

let job_bytes = rkyv::to_bytes::<_, 256>(&job)?;
socket.send(job_bytes.as_slice())?;

// Worker (PULL)
let socket = nng::Socket::new(nng::Protocol::Pull0)?;
socket.listen("tcp://0.0.0.0:5555")?;

loop {
    let msg = socket.recv()?;
    let job = rkyv::check_archived_root::<TranscriptionJob>(&msg)?;
    process_job(&job).await?;
}
```

**REQ/REP for Status Updates**:
```rust
// API Gateway (REQ)
let socket = nng::Socket::new(nng::Protocol::Req0)?;
socket.dial("tcp://job-router:5556")?;

socket.send(job_id.as_bytes())?;
let status = socket.recv()?;

// Job Router (REP)
let socket = nng::Socket::new(nng::Protocol::Rep0)?;
socket.listen("tcp://0.0.0.0:5556")?;

loop {
    let job_id = socket.recv()?;
    let status = get_job_status(&job_id)?;
    socket.send(&status)?;
}
```

### rkyv Serialization

Zero-copy deserialization for internal messages:

```rust
use rkyv::{Archive, Deserialize, Serialize, with::AsString};

#[derive(Archive, Serialize, Deserialize)]
#[archive(check_bytes)]  // Enable validation
pub struct AudioChunk {
    pub job_id: String,
    pub sequence: u32,
    #[with(rkyv::with::Raw)]  // Zero-copy for large data
    pub data: Vec<u8>,
    pub timestamp_ms: u64,
}

// Serialize (sender)
let bytes = rkyv::to_bytes::<_, 4096>(&chunk)?;
socket.send(&bytes)?;

// Deserialize (receiver) - ZERO COPY
let archived = rkyv::check_archived_root::<AudioChunk>(&bytes)?;
let data: &[u8] = &archived.data;  // No allocation!
```

---

## Scaling Strategy

### Horizontal Scaling

| Node Type | Scale Trigger | Scale Action |
|-----------|---------------|--------------|
| API Gateway | Requests/sec > 1000 | Add node |
| GPU Worker | Queue depth > 100 | Add GPU node |
| CPU Worker | Batch queue > 1000 | Add CPU nodes |

### Pool Placement

- Realtime and high-priority jobs, and all streaming sessions, need the GPU pool.
- Batch and low-priority jobs can run on the CPU pool, and on preemptible nodes where the firm's policy allows.
- A baseline of GPU nodes stays up for streaming; the rest scale on queue depth.

### Capacity Planning

| Load Level | GPU Workers | CPU Workers |
|------------|-------------|-------------|
| Low (1k hrs/day) | 2 | 4 |
| Medium (10k hrs/day) | 8 | 16 |
| High (100k hrs/day) | 32 | 64 |

---

## Rust Crate Summary

| Category | Crate | Purpose |
|----------|-------|---------|
| **Web** | `axum` | REST API, routing |
| **Async** | `tokio` | Runtime, tasks |
| **WebSocket** | `tokio-tungstenite` | Streaming |
| **ASR** | `whisper-rs` | Transcription |
| **Audio** | `symphonia` | Decode MP3/WAV/etc |
| **Messaging** | `nng` | Inter-node |
| **Serialization** | `rkyv` | Zero-copy |
| **KV Store** | `sled` | Local state |
| **SQL** | `rusqlite` | Control plane |
| **Analytics** | `duckdb` | Usage analytics |
| **S3** | `aws-sdk-s3` | Object storage |
| **Redis** | `redis` | Job queue |
| **Auth** | `jsonwebtoken` | JWT handling |
| **Tracing** | `tracing` | Observability |

---

## Deployment

### Container Images

```dockerfile
# API Gateway
FROM rust:1.82-slim AS builder
WORKDIR /app
COPY . .
RUN cargo build --release --bin api-gateway

FROM debian:bookworm-slim
COPY --from=builder /app/target/release/api-gateway /usr/local/bin/
ENTRYPOINT ["api-gateway"]
```

```dockerfile
# GPU Worker
FROM nvidia/cuda:12.4-runtime-ubuntu22.04 AS runtime
RUN apt-get update && apt-get install -y libssl3
COPY --from=builder /app/target/release/asr-worker /usr/local/bin/
COPY models/distil-whisper-v3.bin /models/
ENTRYPOINT ["asr-worker", "--model", "/models/distil-whisper-v3.bin"]
```

### Kubernetes Resources

```yaml
# GPU Worker Deployment
apiVersion: apps/v1
kind: Deployment
metadata:
  name: asr-worker-gpu
spec:
  replicas: 4
  template:
    spec:
      containers:
      - name: worker
        image: voicegate/asr-worker:latest
        resources:
          limits:
            nvidia.com/gpu: 1
            memory: "32Gi"
          requests:
            cpu: "4"
            memory: "16Gi"
```
