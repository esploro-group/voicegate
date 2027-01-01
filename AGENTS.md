# AGENTS.md

Notes for coding agents (and people) working on voicegate: voice AI for
regulated finance that runs inside a firm's own Azure, AWS or GCP tenancy.
It covers compliance recording, transcription, voice analytics and gated voice
agents, with every recording, transcript and access event on a hash-chained
ledger. [docs/PLAN.md](docs/PLAN.md) is the design; [ROADMAP.md](ROADMAP.md)
summarises the phases.

Today the repository holds the transcription pipeline. Capture, WORM storage
backends, the ledger, retention and the per-cloud deployment modules are not
built yet.

## Commands

Rust 1.85 or later (edition 2024). These match `.github/workflows/ci.yml`.

```sh
cargo build --workspace                       # build everything
cargo check --workspace                       # fast type check
cargo check --all-features                    # includes the worker's `nlp` feature (ONNX Runtime)
cargo fmt --all -- --check                    # format check (`cargo fmt --all` to fix)
cargo clippy --all-targets -- -D warnings     # lint
REDIS_URL=redis://localhost:6379 cargo test --all-features   # tests; some need Redis
cargo test -p voicegate-common                # one crate
```

A local Redis for tests: `docker run --rm -p 6379:6379 redis:7-alpine`.

## Crate map

| Crate | What it holds |
|---|---|
| `crates/voicegate-common` | Shared types. `models/` holds the API models (jobs, transcripts, vocabularies, account, errors, NLP results); `config/` the shared configuration; `control_client.rs` the client the API and worker use to call the control plane (feature `control-client`). |
| `crates/voicegate-client` | Rust client for the REST API: job submit (URL and file), list, get, delete, transcript and account calls, with the models from `voicegate-common`. The CLI is built on it; deskcore uses it as a git dependency. Not published to a registry. |
| `crates/voicegate-api` | API gateway (Axum). `routes/` and `handlers/` for the REST API (`/jobs`, `/jobs/:id/transcript`, `/jobs/:id/captions`, `/jobs/:id/nlp`, `/vocabularies`, `/account`, `/health`); `ws/` for WebSocket streaming; `middleware/auth.rs` for API key checks; `metrics.rs`. |
| `crates/voicegate-worker` | ASR worker. `asr/` (Whisper through whisper-rs), `audio/` (decoding and resampling), `postprocess/` (disfluency and profanity filters), `redaction/` (redacted transcripts through regulus), `nlp/` (sentiment, entities, topics, summaries; behind the `nlp` feature), `worker.rs` (the job loop). |
| `crates/voicegate-control` | Control plane. `tenants/` and `db.rs` (SQLite), `analytics/` (DuckDB usage tables), `http/` (internal API: auth, limits, usage), `maintenance.rs` (scheduled tasks). |
| `crates/voicegate-cli` | The `voicegate` command-line client for the REST API, built on `voicegate-client`. |

Other directories:

- `sdks/python`, `sdks/node`: clients for the REST and streaming API.
- `docs/`: architecture, API specification (`api-specification.yaml`), SDK and deployment docs, and the plan.
- `docker/`, `deploy/`: container images, Compose and Kubernetes manifests.
- `config/`: example configuration.

The REST API follows the Rev.ai job API shape. Keep request and response field
names stable unless an issue says otherwise.

## Rules

- One issue per pull request, linked with `Fixes #N`, with a line in
  `CHANGELOG.md` under `## [Unreleased]`.
- Run `cargo fmt`, `cargo clippy` and the tests before you push.
- Audio, transcripts and keys never leave the firm's deployment. Do not add
  calls to outside APIs.
- The ledger is append-only. Changes to recording, transcript or ledger
  deletion, redaction or hashing need a design discussion in the issue first.
- Synthetic data only in tests, fixtures and docs. No real call audio, real
  transcripts or real personal data.
- No secrets in code, examples or fixtures.
- Don't change accuracy figures or performance numbers in docs without a
  reproducible run to back them.
- Don't publish to any package registry, and don't create tags or releases.
  Those are maintainer tasks.
- Say in the pull request description that a coding agent helped.
