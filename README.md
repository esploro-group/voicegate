<p align="center">
  <img src="docs/assets/logo.svg" width="160" alt="voicegate" />
</p>

<h3 align="center">Voice AI for regulated finance, running inside your own cloud.</h3>

<p align="center">
  Record, transcribe and review calls in your own Azure, AWS or GCP account, or on your own servers.
  The audio, the transcripts and the models never leave it.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-14324f.svg"></a>
  <a href="Cargo.toml"><img alt="Rust 1.91+" src="https://img.shields.io/badge/rust-1.91%2B-14324f.svg"></a>
  <a href="docs/asr-engines.md"><img alt="ASR: tinyasr, CPU, 75 languages" src="https://img.shields.io/badge/ASR-tinyasr%20%C2%B7%20CPU%20%C2%B7%2075%20languages-b79b52.svg"></a>
  <a href="ROADMAP.md"><img alt="Status: alpha" src="https://img.shields.io/badge/status-alpha-b79b52.svg"></a>
</p>

Banks, brokers and wealth firms have to record many of their calls and keep those recordings
for years. Then they have to find, review and hand over the right ones when a regulator or
a complaint asks. Most tools for this send your audio to someone else's cloud.

voicegate keeps it all in yours. You give it a recording and it turns the audio into text
with a speech model that runs on ordinary CPUs inside your account. It stores the result next
to the audio and records where every word came from: which model, which version and which
file checksum. Retention rules, legal holds, reviewer access and redaction are designed to sit
on top of that, connected to the other esploro-group projects ([integrations](#integrations)).

```text
$ curl -s http://127.0.0.1:8080/jobs/$JOB/transcript -H "Accept: text/plain" -H "Authorization: Bearer $KEY"
Speaker 0: And so my fellow Americans. Ask not what your country can do for you. Ask what you can do for your country.
```

<sub>Real output from the local stack: an 11-second clip (from President Kennedy's 1961 inaugural
address, used in the test suite), transcribed on CPU by the default tinyasr English model in
under half a second.</sub>

## What a compliance team gets

| | |
|---|---|
| **Nothing leaves your tenancy** | The API, the workers, the queue and storage all run in your account. The speech models are files you download once and keep; there is no call out to a hosted speech service. |
| **Transcription on ordinary CPUs** | The default engine is [tinyasr](https://github.com/dkaraush/tinyasr): INT4 speech models of about 30–40 MB each, covering 75 languages, with automatic language detection. No GPU needed. Whisper is available as an option ([ASR engines](docs/asr-engines.md)). |
| **Every transcript says where it came from** | Each transcript records the engine, the model file, the Hugging Face revision it was pinned to and the file's SHA-256. The worker checks those hashes before it loads a model and refuses to start if they don't match. |
| **Hours of audio by desk and model** | The control plane counts how much audio each desk or team processed, and on which engine and model, for capacity planning and internal reporting (`GET /account`, daily and monthly tables in DuckDB). A job is never refused because of how much audio came before it; only the deployment's rate limits apply. |
| **One command to try it** | `docker compose up` starts the whole stack on a laptop, CPU only, with a test API key ([local guide](docs/deployment/local.md)). |
| **Kubernetes and cloud guides** | Manifests and walkthroughs for Kubernetes and for AWS, Azure and GCP ([deployment](docs/deployment/)). Every container runs as a non-root user. |
| **A familiar API** | The REST API follows the Rev.ai job API shape, so clients written for that API can point at voicegate. Node and Python SDKs are in [`sdks/`](sdks/). |

**Being built** ([roadmap](ROADMAP.md)): immutable storage (S3 Object Lock, Azure immutable blobs,
GCS bucket lock) under your own keys, a hash-chained evidence ledger with `voicegate verify`,
retention and legal holds by desk and jurisdiction, SIPREC and Microsoft Teams capture, search and
review with every access logged, and export bundles for regulator requests.

voicegate doesn't decide what you must record or how long to keep it. You set the policy;
voicegate keeps the evidence that the policy ran.

## Use it from Claude Code or Codex

You don't need to know Rust or Docker. Open this repository in Claude Code or Codex (the
agent instructions are in [AGENTS.md](AGENTS.md)) and ask, for example:

- *"Start voicegate locally with Docker, then transcribe `crates/voicegate-worker/tests/fixtures/jfk.wav` and show me the transcript and which model produced it."*
- *"Download the tinyasr models for English, German and Hindi and switch the worker to automatic language detection."*
- *"Walk me through deploying voicegate to our AWS account using docs/deployment/clouds.md. Don't create anything until I confirm each step."*
- *"Pick a good first issue in this repo that fits an afternoon, and explain what it would change."*

## Quickstart

You need Docker with Compose. From a clone:

```sh
git clone https://github.com/esploro-group/voicegate && cd voicegate
cp .env.example .env
docker compose --env-file .env -f docker/docker-compose.yml up --build -d
```

The first start builds the images and downloads the English tinyasr model (about 38 MB),
pinned to a fixed Hugging Face commit and checked by SHA-256. The stack runs on CPU, and only
the API port is opened, on `127.0.0.1:8080`. Then submit a recording:

```sh
set -a; . ./.env; set +a
curl -s -X POST http://127.0.0.1:8080/jobs \
  -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY" -H "Content-Type: application/json" \
  -d '{"media_url": "http://host.docker.internal:8765/sample.wav", "language": "en"}'
```

The [local guide](docs/deployment/local.md) shows how to serve a file from your machine, follow
the job, fetch the transcript and captions, and clean up.

**Without Docker** (for development; needs Rust 1.91+):

```sh
scripts/fetch-models.sh /tmp/tinyasr en          # pinned download, sha256-checked
VOICEGATE_TINYASR_MODEL_DIR=/tmp/tinyasr \
  cargo test -p voicegate-worker --test tinyasr_model -- --nocapture
```

That transcribes the test clip and prints the transcript with its provenance block:

```json
"asr": {
  "engine": "tinyasr",
  "engine_version": "tinyasr c2e03f26442a (format 10)",
  "model_id": "TelegramMessenger/TinyASR/models/en-ru-uk.tzf.gz",
  "model_revision": "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239",
  "model_sha256": "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
  "language": "en",
  "language_source": "config"
}
```

## How it fits together

```mermaid
flowchart LR
    subgraph sources["Recordings"]
        UP["Upload or URL"]
        SIP["SIPREC / Teams<br/>(planned)"]
    end
    subgraph tenancy["Your cloud account or data centre"]
        API["voicegate-api<br/>REST + WebSocket"]
        CTL["voicegate-control<br/>tenants, keys, routing"]
        Q[("Redis<br/>job queue")]
        W["voicegate-worker<br/>audio, ASR, NLP"]
        M[("tinyasr models<br/>pinned + sha256")]
        S3[("Object storage<br/>your bucket, your keys")]
        L[("Evidence ledger<br/>(planned, regulog scheme)")]
    end
    UP --> API
    SIP -.-> API
    API --> CTL
    API --> Q --> W
    M --> W
    W --> S3
    API --> S3
    W -.-> L
    API -.-> L
    S3 --> REV["Review, search, export<br/>(deskcore apps, planned)"]
```

| Crate | What it does |
|---|---|
| [`voicegate-api`](crates/voicegate-api/) | HTTP and WebSocket gateway: jobs, transcripts, captions, NLP results |
| [`voicegate-control`](crates/voicegate-control/) | Control plane: tenants, API keys, job routing, usage records |
| [`voicegate-worker`](crates/voicegate-worker/) | Audio pipeline, ASR (tinyasr by default, Whisper as an option), NLP and post-processing |
| [`voicegate-common`](crates/voicegate-common/) | Shared types and configuration |
| [`voicegate-client`](crates/voicegate-client/) | Rust client library for the REST API, for the CLI and deskcore's desktop apps |
| [`voicegate-cli`](crates/voicegate-cli/) | Command-line client, built on `voicegate-client` |

Internals: [docs/architecture.md](docs/architecture.md). The plan for capture, storage, the
ledger and retention: [docs/PLAN.md](docs/PLAN.md).

## Integrations

voicegate is built to plug into the rest of esploro-group rather than stand alone. Each row links
to open issues that one person can take on, usually one here and a matching one in the other repo.
None of these is built yet except the last two rows.

| With | What the integration does | Issues |
|---|---|---|
| [regulog](https://github.com/esploro-group/regulog) | Every recording, transcript and access becomes an append-only evidence record in regulog's format, and a folder of them can be checked as one chain | [#27](https://github.com/esploro-group/voicegate/issues/27) · [regulog#133](https://github.com/esploro-group/regulog/issues/133) |
| [regulus](https://github.com/esploro-group/regulus) | A policy decision (`POST /v1/check`) before a job is deleted or a transcript is read, and redaction of card numbers and personal data before review or export | [#28](https://github.com/esploro-group/voicegate/issues/28) · [#29](https://github.com/esploro-group/voicegate/issues/29) · [regulus#415](https://github.com/esploro-group/regulus/issues/415) · [regulus#416](https://github.com/esploro-group/regulus/issues/416) |
| [closegate](https://github.com/esploro-group/closegate) | Human sign-off for deleting recordings (later exports and legal-hold release), and who-can-open-recordings in closegate's periodic access review | [#30](https://github.com/esploro-group/voicegate/issues/30) · [#31](https://github.com/esploro-group/voicegate/issues/31) · [closegate#155](https://github.com/esploro-group/closegate/issues/155) · [closegate#156](https://github.com/esploro-group/closegate/issues/156) |
| [carveout](https://github.com/esploro-group/carveout) | Check a call against a rule pack from the facts a reviewer records, and keep the decision with the job | [#32](https://github.com/esploro-group/voicegate/issues/32) · [carveout#126](https://github.com/esploro-group/carveout/issues/126) |
| [lexcore](https://github.com/esploro-group/lexcore) | Retention presets that cite the recording rules by lexcore id and hash, then checked against a Lean model of MiFID II Art 16(7) | [#33](https://github.com/esploro-group/voicegate/issues/33) · [#34](https://github.com/esploro-group/voicegate/issues/34) · [lexcore#187](https://github.com/esploro-group/lexcore/issues/187) · [lexcore#188](https://github.com/esploro-group/lexcore/issues/188) |
| [mpl](https://github.com/esploro-group/mpl) | A read-only MCP server for transcripts, run behind mpl's proxy so agent access is contracted, gated and recorded | [#36](https://github.com/esploro-group/voicegate/issues/36) · [mpl#59](https://github.com/esploro-group/mpl/issues/59) |
| [regllm](https://github.com/esploro-group/regllm) | Synthetic call transcripts with reviewer labels as evaluation data for compliance models | [#35](https://github.com/esploro-group/voicegate/issues/35) · [regllm#323](https://github.com/esploro-group/regllm/issues/323) |
| [shadowdesk](https://github.com/esploro-group/shadowdesk) | Find the recordings behind a proposal or approval, for trade reconstruction | [#37](https://github.com/esploro-group/voicegate/issues/37) · [shadowdesk#63](https://github.com/esploro-group/shadowdesk/issues/63) |
| deskcore apps | A `voicegate-client` library for the adviserdesk and opsdesk desktop apps, and transcript excerpts with a source reference for file notes | [#38](https://github.com/esploro-group/voicegate/issues/38) · [#39](https://github.com/esploro-group/voicegate/issues/39) |
| [tinyasr](https://github.com/dkaraush/tinyasr) | Default speech engine, vendored at a pinned commit with models pinned on Hugging Face | **Working** |
| Kubernetes, AWS, Azure, GCP | Manifests and per-cloud guides | **Working** (Terraform planned) |

See the [integration issues](https://github.com/esploro-group/voicegate/issues?q=is%3Aissue+is%3Aopen+label%3Aintegration).

## Status

Alpha. The transcription path runs end to end on CPU. Capture connectors, immutable storage,
the ledger and retention are not built yet, so don't use voicegate as your system of record
for regulated recordings today. Versions before 1.0 may break between minor releases.

voicegate is designed to help with record-keeping duties such as MiFID II Article 16(7) and
the UK FCA's recording rules, but compliance depends on how you deploy and run it. It is not
certified against any framework.

## Contributing and security

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first and follow
the [code of conduct](CODE_OF_CONDUCT.md). Before you open a PR, run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The control plane links against a prebuilt libduckdb. [CI](.github/workflows/ci.yml) shows the
pinned version and checksum it downloads, and [AGENTS.md](AGENTS.md) maps the code.

Report security issues privately as described in [SECURITY.md](SECURITY.md), not in public
issues. Anything else: [hello@esploro.group](mailto:hello@esploro.group).

Licensed under [Apache-2.0](LICENSE). Third-party components (tinyasr, the tinyasr models,
Silero VAD and the test clip) keep their own licences: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Acknowledgements

The default speech engine is [tinyasr](https://github.com/dkaraush/tinyasr) by
[@dkaraush](https://github.com/dkaraush) (Apache-2.0), with models published by Telegram on Hugging Face at
[TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR). Voice activity
detection uses [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).

## Part of Esploro

voicegate is built by [Esploro](https://www.esploro.group), which does evidence-first investment
research and open-sources the tools it builds to do it.

| Project | What it does |
|---|---|
| [closegate](https://github.com/esploro-group/closegate) | The policy chokepoint for finance AI agents: one gate, human sign-off, an append-only audit log. |
| [regulus](https://github.com/esploro-group/regulus) | The EU and UK compliance plane for Google ADK agents: audit trail, retention, kill switch and framework-mapped evidence. |
| [regulog](https://github.com/esploro-group/regulog) | Compliance checks inside AI agents, with an audit trail and proof records you can re-run. |
| [lexcore](https://github.com/esploro-group/lexcore) | Financial regulation as Lean 4, pinned to its source text, with kernel-checked proofs. |
| [carveout](https://github.com/esploro-group/carveout) | Fail-closed regulation checks: hash-pinned provisions, every carve-out handled or escalated. |
| [regllm](https://github.com/esploro-group/regllm) | Regulation turned into cited fine-tuning data, test sets and a grader for the training service you already use. |
| [mpl](https://github.com/esploro-group/mpl) | Contracts, policy and proof for supervised finance agents: an MCP/A2A proxy. |
| [shadowdesk](https://github.com/esploro-group/shadowdesk) | An agent trading desk for your own account: the agent proposes, a fixed risk gate decides. |

## Further reading

[*Governed by Design*](https://github.com/esploro-group/governed-by-design) is an open book series
from Esploro Group Press on building compliant AI agents in financial services. These chapters
discuss the problems this project addresses:

- *Governance & Risk*, Chapter 10: [Observability and Audit Evidence](https://esploro-group.github.io/governed-by-design/governance/gov-10/)
- *Implementation & Operations*, Chapter 9: [Privacy Implementation](https://esploro-group.github.io/governed-by-design/implementation/imp-9/)
- *Architecture & Strategy*, Chapter 11: [Observability Architecture](https://esploro-group.github.io/governed-by-design/architecture/arc-11/)

<!-- contributors:start -->
## Contributors

Thank you to everyone who has contributed:

<!-- avatars: <img src= entries go on this line --><a href="https://github.com/Fr0styBox" title="Fr0styBox"><img src="https://github.com/Fr0styBox.png?size=96" width="48" height="48" alt="Fr0styBox"></a><a href="https://github.com/SuNeK9" title="SuNeK9"><img src="https://github.com/SuNeK9.png?size=96" width="48" height="48" alt="SuNeK9"></a><a href="https://github.com/eriner13" title="eriner13"><img src="https://github.com/eriner13.png?size=96" width="48" height="48" alt="eriner13"></a><a href="https://github.com/CerealNose" title="CerealNose"><img src="https://github.com/CerealNose.png?size=96" width="48" height="48" alt="CerealNose"></a><a href="https://github.com/chiragdhunna" title="chiragdhunna"><img src="https://github.com/chiragdhunna.png?size=96" width="48" height="48" alt="chiragdhunna"></a><a href="https://github.com/NirbhaySirsikar" title="NirbhaySirsikar"><img src="https://github.com/NirbhaySirsikar.png?size=96" width="48" height="48" alt="NirbhaySirsikar"></a><a href="https://github.com/kindragos" title="kindragos"><img src="https://github.com/kindragos.png?size=96" width="48" height="48" alt="kindragos"></a><a href="https://github.com/humoge7502" title="humoge7502"><img src="https://github.com/humoge7502.png?size=96" width="48" height="48" alt="humoge7502"></a><a href="https://github.com/athna" title="athna"><img src="https://github.com/athna.png?size=96" width="48" height="48" alt="athna"></a><a href="https://github.com/JayadityaVetsa" title="JayadityaVetsa"><img src="https://github.com/JayadityaVetsa.png?size=96" width="48" height="48" alt="JayadityaVetsa"></a><a href="https://github.com/suirindo" title="suirindo"><img src="https://github.com/suirindo.png?size=96" width="48" height="48" alt="suirindo"></a><a href="https://github.com/chandanKumar-k" title="chandanKumar-k"><img src="https://github.com/chandanKumar-k.png?size=96" width="48" height="48" alt="chandanKumar-k"></a>

Want to join them? Pick a [good first issue](https://github.com/esploro-group/voicegate/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22+no%3Aassignee), comment to claim it, and see [CONTRIBUTING.md](CONTRIBUTING.md).
Your merged work also counts toward **[Esploro talent](https://github.com/esploro-group/talent)**, the hub where organisations find and hire people who have shipped esploro-group projects.
<!-- contributors:end -->
