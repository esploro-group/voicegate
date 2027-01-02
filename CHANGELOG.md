# Changelog

All notable changes to voicegate are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html). Before 1.0, minor
versions may contain breaking changes.

## [Unreleased]

### Added

- **Transcript redaction through regulus**: a redacted transcript is stored next to the
  original and served by default; failures never fall back to the original (#29).
  Off unless `VOICEGATE_REGULUS_URL` is set. See `docs/integrations/regulus.md`.
- **Redaction retries and evidence**: a failed redaction is tried again with backoff and is
  `failed` after the last attempt. A completed one records its match counts, regulus's audit
  reference and the redacted version's SHA-256 on the job. The original's SHA-256 is kept in
  the job's `metadata.json` (#29).
- **Conditional metadata writes**: the worker writes a job's `metadata.json` with `If-Match`
  on the ETag it read, so a redaction attempt that outlives its claim cannot overwrite a
  newer result, and it schedules nothing further. Stores that answer `NotImplemented` get
  plain writes as before (#60).

- **closegate sign-off**: job deletion goes through closegate's POST /gate/tool-call (fail closed), with held deletions waiting for a second person (#30)

- **voicegate-mcp**: read-only MCP tools (list_jobs, get_job, get_transcript) for agents, documented to run behind mpl-proxy (#36)

- **voicegate-client**: the REST client moves out of `voicegate-cli` into a library crate,
  so deskcore's desktop apps can depend on it instead of writing the HTTP calls again (#38).

- Synthetic call transcript examples with per-record labels and a deterministic Python exporter for RegLLM (#35).

- `GET /jobs/{id}/transcript` accepts optional `from` and `to` times in seconds.
  JSON and plain text include a source reference to the full stored transcript.
- tinyasr is the default ASR engine: CPU-only INT4 models, 75 languages, tinylid
  language detection. Whisper moves behind the `voicegate-worker` cargo feature
  `whisper`. Config: `[asr] engine`, `[asr.tinyasr]`, `VOICEGATE_ASR_ENGINE`,
  `VOICEGATE_TINYASR_MODEL_DIR`, `VOICEGATE_TINYASR_LANGUAGES`. See `docs/asr-engines.md`.
- `scripts/fetch-models.sh` and `models/manifest.toml`: model downloads pinned to a
  Hugging Face commit and checked against recorded sha256 values.
- Transcripts record `metadata.asr` (engine, model id, revision, model sha256).
- One-command local stack: `docker compose --env-file .env -f docker/docker-compose.yml up --build -d`
  starts api, control, worker, Redis and S3-compatible storage on CPU, with a
  one-shot `models` service that fetches the tinyasr models and a `dev-seed`
  service that creates a local API key.
- Kubernetes manifests for the control plane, a model-fetch initContainer for
  workers, a non-root security context on every pod, and a `kustomization.yaml`.
- Deployment guides: `docs/deployment/local.md`, `kubernetes.md` and `clouds.md`.
- CI workflow: fmt, clippy, build, test, cargo-audit, a compose config check and
  a local `docker build` of each image.
- Community files for the public repository: `CONTRIBUTING.md`,
  `CODE_OF_CONDUCT.md`, `SECURITY.md`, `AGENTS.md`, `ROADMAP.md`, issue
  templates and a pull request template.

### Changed

- **voicegate-mcp** reads `source.version` from the API JSON response to set `redacted`, supports requesting `version: "redacted"`, formats `text` locally via `voicegate-common`, fails closed on missing or unknown versions, and surfaces HTTP `409` `ApiError` messages (#58).
- **voicegate-client** returns typed gate refusals with reason and clause, and typed
  HTTP statuses for unmapped errors, while preserving the gate refusal message
  shown by the CLI (#54, item 2).

- **voicegate-client** streams file uploads from disk without loading the entire file
  into memory (#54).

- **Usage accounting**: the control plane records audio hours per tenant, engine and model; cost, balances, plans and the free-tier reset are removed (breaking: /account shape) (#23)
  - `GET /account` returns `email` and `usage` (`total_duration_seconds`,
    `job_count`, `by_model` per engine, model id and model revision). The
    `balance_seconds`, `balance_minutes`, `free_balance_seconds` and `plan`
    fields are removed now rather than kept as deprecated: they never reflected
    anything real in a deployment inside the firm's own tenancy. The Node SDK
    `Account` type follows; the Python SDK gains `get_account()`; the CLI's
    `voicegate account` shows hours per model.
  - The Node SDK's `InsufficientBalanceError` and the `insufficient_balance`
    error code are removed; no job is refused for the audio already processed.
    Rate limits (`rate_limits`) are unchanged.
  - Control plane schemas are now versioned forward migrations (SQLite
    `PRAGMA user_version`, DuckDB `schema_migrations`). Migration 2 adds
    `engine`, `model_id` and `model_revision` to `usage_records` and drops its
    cost column, drops the balance columns from `tenants`, and replaces the
    DuckDB `daily_usage` and `monthly_billing` tables with `daily_usage_by_model`
    and `monthly_usage`. Durations and job counts are copied across; usage
    recorded before the migration shows engine `unknown` and model id
    `legacy:<tier>`.
  - The worker reports the transcript's `metadata.asr` engine, model id and
    revision with each job. `docker/dev-seed.sh` waits for migration 2 and no
    longer writes the removed columns.
- README: each integration row links to its tracking issues here and in the other repo.

- Docs, SDK metadata and crate descriptions describe voicegate as software that
  runs inside the firm's own tenancy. Commercial content and competitive targets
  were removed from `docs/architecture.md`, and internal notes from
  `docs/PLAN.md`. The Rev.ai job API shape is stated as a
  compatibility property, not as a replacement claim.
- Dockerfiles: multi-stage builds, slim Debian runtime, UID 10001, CPU by
  default; the worker takes `WORKER_FEATURES` and `RUNTIME_IMAGE` build args for
  the optional Whisper and GPU image.
- Licence changed from MIT to Apache-2.0.
- Local object storage moved from MinIO to the Versity S3 Gateway, because MinIO
  no longer publishes community container images.

### Fixed

- CI is green: clippy passes with `-D warnings` across the workspace, the
  `test_detect_mp3_id3` fixture is a realistic length, and `cargo audit` passes
  after a lockfile update and `rusqlite` 0.32 -> 0.44 (bundled SQLite)
  (#1, #2, #3, #4, #42).
- The api and worker read `VOICEGATE_REDIS_URL`, `VOICEGATE_S3_*`, `VOICEGATE_HOST`
  and `VOICEGATE_PORT` from the environment; before, they always used built-in
  defaults and could not reach Redis in a container.
- API routes use the `{id}` path syntax that axum 0.8 requires; the api no
  longer panics at startup.
- The worker image ships `models/manifest.toml` next to `fetch-models.sh`.
- `docs/sdk/python.md` examples use the names and options the Python SDK
  provides: `submit_job_url` / `submit_job_file` keyword arguments,
  `get_transcript_srt` / `get_transcript_vtt`, the real streaming client and
  error fields. Before, the page imported `JobOptions` and called
  `get_captions`, which do not exist (#9).
- The worker's optional nlp feature compiles again and is checked in CI (#47).

### Removed

- Per-minute price tables in the control plane. Usage time is still metered
  per tenant; the recorded cost is zero.

- The release workflow that pushed images to GHCR and created GitHub releases.
