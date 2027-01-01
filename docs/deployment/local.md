# Run voicegate on your own machine

This guide starts the whole voicegate stack on one computer with Docker. It
needs no GPU and no cloud account. Everything stays on your machine.

## What you need

- Docker Engine 24 or later (or Docker Desktop) with Docker Compose v2.
  Check with `docker compose version`.
- About 8 GB of free memory and 15 GB of free disk for the first build.
- Internet access on the first run, to download base images, Rust crates and
  the tinyasr speech model from Hugging Face.

The first build compiles the Rust workspace inside Docker and takes a while
(often 10 to 20 minutes). Later builds reuse the cache.

## Start it

From the repository root:

```bash
cp .env.example .env
docker compose --env-file .env -f docker/docker-compose.yml up --build -d
```

`.env` holds local placeholder secrets. Change them if anyone else can reach
your machine, and never commit `.env` (it is in `.gitignore`).

Compose starts these services, in this order:

| Service | What it does | Runs until |
|---------|--------------|------------|
| `redis` | Job queue | stopped |
| `s3-init`, `s3` | S3-compatible object storage on a local volume ([Versity S3 Gateway](https://github.com/versity/versitygw)), with the `voicegate-data` bucket | `s3-init` exits; `s3` runs until stopped |
| `models` | Runs `scripts/fetch-models.sh /models/tinyasr en`, which downloads the tinyasr model files and checks their SHA-256, into the `tinyasr-models` volume | exits when done |
| `control` | Control plane: tenants, API keys, usage (SQLite and DuckDB on the `control-data` volume) | stopped |
| `dev-seed` | Creates a development tenant whose API key is `VOICEGATE_DEV_API_KEY` from `.env` | exits when done |
| `api` | HTTP and WebSocket API on `http://127.0.0.1:8080` | stopped |
| `worker` | Takes jobs from the queue and transcribes them with tinyasr on CPU | stopped |

Check progress:

```bash
docker compose --env-file .env -f docker/docker-compose.yml ps -a
docker compose --env-file .env -f docker/docker-compose.yml logs -f api worker
```

`models`, `s3-init` and `dev-seed` should show `Exited (0)`. The other services
should show `healthy`. Only the API port is published, and only on 127.0.0.1.
If port 8080 is taken, set `VOICEGATE_API_HOST_PORT` in `.env`.

Tip: to type less, run `export COMPOSE_FILE=docker/docker-compose.yml` and
`export COMPOSE_ENV_FILES=.env`, then use plain `docker compose ...`.

## Check that it answers

```bash
curl -s http://127.0.0.1:8080/health
curl -s http://127.0.0.1:8080/health/ready
```

`/health` returns `{"status":"healthy",...}`. `/health/ready` also checks Redis
and object storage.

## Submit a test job

The API takes a job as JSON with a `media_url` that the worker downloads. Any
HTTP or HTTPS URL the worker container can reach works. To use a file on your
own machine, serve its folder over HTTP for the length of the test. The worker
reaches your machine as `host.docker.internal`:

```bash
# In a second terminal, in the folder that holds sample.wav.
# This serves that folder to your local network until you press Ctrl+C.
python3 -m http.server 8765 --bind 0.0.0.0
```

Then, from the repository root:

```bash
set -a; . ./.env; set +a      # loads VOICEGATE_DEV_API_KEY

# Submit the job (POST /jobs)
curl -s -X POST http://127.0.0.1:8080/jobs \
  -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"media_url": "http://host.docker.internal:8765/sample.wav", "language": "en"}'
```

The response is the job, including its `id` (for example `job_...`). Use it to
follow the job:

```bash
JOB=job_...   # the id from the response

# Status (GET /jobs/{id})
curl -s http://127.0.0.1:8080/jobs/$JOB \
  -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY"

# Transcript as JSON, once the status is "transcribed" (GET /jobs/{id}/transcript)
curl -s http://127.0.0.1:8080/jobs/$JOB/transcript \
  -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY"

# The same transcript as plain text
curl -s http://127.0.0.1:8080/jobs/$JOB/transcript \
  -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY" \
  -H "Accept: text/plain"

# Captions (GET /jobs/{id}/captions) and the list of jobs (GET /jobs)
curl -s http://127.0.0.1:8080/jobs/$JOB/captions -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY"
curl -s http://127.0.0.1:8080/jobs -H "Authorization: Bearer $VOICEGATE_DEV_API_KEY"
```

The full route list is in [`docs/api-specification.yaml`](../api-specification.yaml).

## Stop and clean up

```bash
# Stop the stack and keep its data (queue, objects, tenants, models)
docker compose --env-file .env -f docker/docker-compose.yml down

# Stop and delete all its data volumes too
docker compose --env-file .env -f docker/docker-compose.yml down -v

# Also delete the images this stack built
docker compose --env-file .env -f docker/docker-compose.yml down -v --rmi local
```

`down -v` deletes the downloaded tinyasr models as well, so the next start
downloads them again.

## Settings

All settings come from `.env`. The table shows which service reads each one.

| Variable | Used by | Read by the code today |
|----------|---------|------------------------|
| `VOICEGATE_INTERNAL_SECRET` | api, worker, control | yes |
| `VOICEGATE_CONTROL_PLANE_URL` | api, worker (set by compose) | yes |
| `VOICEGATE_DB_PATH`, `VOICEGATE_ANALYTICS_PATH`, `VOICEGATE_INTERNAL_API_PORT` | control | yes |
| `VOICEGATE_WORKER_TYPE`, `VOICEGATE_METRICS_PORT` | worker | yes |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, `AWS_ENDPOINT_URL_S3` | api, worker (set by compose from `S3_*`) | yes, by the AWS SDK |
| `VOICEGATE_ASR_ENGINE`, `VOICEGATE_TINYASR_MODEL_DIR`, `VOICEGATE_TINYASR_LANGUAGES` | worker | with the tinyasr engine |
| `VOICEGATE_REDIS_URL`, `VOICEGATE_S3_BUCKET`, `VOICEGATE_S3_REGION`, `VOICEGATE_S3_ENDPOINT`, `VOICEGATE_S3_PATH_STYLE` | api, worker | yes |
| `VOICEGATE_REGULUS_URL`, `VOICEGATE_REGULUS_TIMEOUT_MS` | api, worker | yes |
| `VOICEGATE_REGULUS_TOKEN` | worker | yes |
| `VOICEGATE_HOST`, `VOICEGATE_PORT` | api | yes |
| `VOICEGATE_DEV_API_KEY` | dev-seed (local only) | yes |

## Known gaps

These are in the Rust code, not in the deployment files, and are tracked
separately:

- The control plane has no endpoint for creating tenants or API keys. The
  `dev-seed` service fills that gap for local use only.
- The worker reads `media_url` only; `source_config` is accepted by the API but
  not used.

## Optional: Prometheus and Grafana

```bash
docker compose --env-file .env -f docker/docker-compose.yml --profile monitoring up -d
```

Prometheus is on `http://127.0.0.1:9091` and Grafana on
`http://127.0.0.1:3000` (user `admin`, password `GRAFANA_ADMIN_PASSWORD`).

## Optional: the Whisper engine and GPU image

The default worker image has only tinyasr. To build a worker with the optional
Whisper engine (cargo feature `whisper`), set `WORKER_FEATURES=whisper` in
`.env` and rebuild, or build the image directly:

```bash
docker build -f docker/Dockerfile.worker \
  --build-arg WORKER_FEATURES=whisper \
  --build-arg RUNTIME_IMAGE=nvidia/cuda:12.6.3-runtime-ubuntu24.04 \
  -t voicegate-worker:local-gpu .
```

Run it with `VOICEGATE_ASR_ENGINE=whisper`, `VOICEGATE_WORKER_TYPE=gpu`, a
Whisper model file you provide, and the NVIDIA Container Toolkit
(`--gpus all`). Two limits today: nothing in this repository downloads Whisper
models, and the builder stage has no CUDA toolkit, so whisper.cpp is compiled
without CUDA support. GPU acceleration needs a CUDA builder image and the
whisper-rs `cuda` feature, which are not set up yet.

## Image reference

| Image | Dockerfile | Build args |
|-------|------------|------------|
| `voicegate-api:local` | `docker/Dockerfile.api` | `RUST_VERSION`, `RUNTIME_IMAGE` |
| `voicegate-control:local` | `docker/Dockerfile.control` (target `runtime`) | `RUST_VERSION`, `RUNTIME_IMAGE`, `DUCKDB_VERSION` and its SHA-256 sums |
| `voicegate-control-dev-seed:local` | `docker/Dockerfile.control` (target `dev-seed`) | local use only |
| `voicegate-worker:local` | `docker/Dockerfile.worker` | `RUST_VERSION`, `RUNTIME_IMAGE`, `WORKER_FEATURES` |

All images build in two stages (a Rust builder on Debian bookworm, then a
slim runtime on Debian trixie), run as the non-root user `voicegate`
(UID 10001), and are built locally only. Nothing in this repository pushes
images to a registry.
