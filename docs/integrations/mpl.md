# Read Voicegate jobs through mpl

**Treat transcripts as unredacted.** Both formats return
`{"redacted":false,"transcript":...}`. The transcript is the text or JSON
returned by the REST API. That is the redacted version when
[redaction](regulus.md) is on, but this server does not report it yet. Asking
for `version: "redacted"` returns an error without fetching the original.

Keep the client, proxy, server and records inside the deployment. Anyone who
can connect to the server can use its service key. Use an isolated network
namespace or equivalent access controls so only mpl can reach the server.
Loopback alone does not isolate local users. Do not give a desktop assistant
access to real calls unless it can keep them inside the deployment.

## Start the server

From the Voicegate checkout, build with `cargo build -p voicegate-mcp`.
Give only the server process a scoped `VOICEGATE_API_KEY` through your secret
manager. Set `VOICEGATE_API_URL` to the API base before `/jobs` (default
`http://127.0.0.1:8080`). Use HTTPS for a remote API. Requests use Bearer
authentication and do not follow redirects.

```sh
target/debug/voicegate-mcp --http 127.0.0.1:8090
```

This serves streamable HTTP at `/mcp`. Without arguments the binary uses
stdio for a local MCP host.

## Put the proxy in front

For a local check with **synthetic data only**, in a separate shell run:

```sh
mpl proxy http://127.0.0.1:8090 --listen 127.0.0.1:9443 --proof-records ./proofs
claude mcp add --transport http voicegate http://127.0.0.1:9443/mcp
```

The client connects to port 9443. Port 8090 would bypass the proxy.
For the standalone `mpl-proxy --config mpl-config.yaml` binary the equivalent
development settings are:

```yaml
transport:
  listen: "127.0.0.1:9443"
  upstream: "127.0.0.1:8090"
  protocol: http
mpl:
  registry: "./registry"
  mode: transparent
  enforce_schema: false
  enforce_assertions: false
  proof_records_dir: "./proofs"
observability:
  metrics_port: null
```

Transparent mode records calls without enforcing policy. Configure the
[tool contracts](https://github.com/esploro-group/mpl/issues/59) and your
deployment's access policies before allowing real data. Keep proof files
private.

## Check a call

1. Run `tools/list`. The only tools are `list_jobs`, `get_job` and `get_transcript`.
2. Call `list_jobs` with `{"limit":5}`. The limit defaults to 20 and accepts
   1–100. The API has no date filter, so `since` (inclusive RFC 3339, e.g.
   `2026-01-01T00:00:00Z`) filters the first page of up to 100 entries
   before the limit is applied. This is not a full historical search.
3. Use a synthetic job ID with `get_job` and then call `get_transcript` with
   `{"job_id":"job_demo","format":"text"}` or use `"json"`. Check that
   `redacted` is false. Missing jobs produce a tool error.
4. Find the new JSON file for the call in `./proofs` and run
   `mpl verify-record ./proofs/<filename>.json` with its actual filename.
   This checks the record's integrity, not whether the transcript is safe to share.
