# Transcript redaction through regulus

By default voicegate stores and serves transcripts as transcribed. To have
[regulus](https://github.com/esploro-group/regulus) redact them, set these and
restart the API and the worker:

| Variable | Set for | Meaning |
|---|---|---|
| `VOICEGATE_REGULUS_URL` | API and worker | Base URL of the firm's regulus control plane, such as `https://regulus.internal:8787`. Redaction is on when this is set. |
| `VOICEGATE_REGULUS_TIMEOUT_MS` | Worker | Time limit for one transcript. Default `10000`. |
| `VOICEGATE_REGULUS_TOKEN` | Worker | Bearer token of that server, if it needs one. |

**Card numbers are not redacted yet.** Regulus's `POST /v1/check` has no card
pattern today
([regulus#416](https://github.com/esploro-group/regulus/issues/416)). See
[Limits](#limits).

Regulus itself serves plain HTTP, so put a TLS proxy in front of it if the
worker runs on another host. The worker sends transcript text to this URL. It
must be a server inside the firm's own deployment. Use HTTPS outside loopback.
The worker ignores `HTTP_PROXY` and similar variables for these requests.

## What is stored

After transcription, the worker sends each sentence to `POST /v1/check` and
stores the result as `jobs/<job_id>/transcript.redacted.json`. The original
`transcript.json` stays as it is.

Every element (word, punctuation mark or space) that overlaps a match reads
`[REDACTED:<pattern>]`, with regulus's pattern name, such as `IBAN`. A
number spread over several elements is redacted in all of them. Timings,
confidence and speakers do not change. Regulus reports no positions, so if a
match could be in more than one place, voicegate redacts all of them.

`GET /jobs/{id}` shows `redaction` as `completed` or `pending`, and
`redaction_detail` says why it is pending.

## What is served

| Request | Redaction completed | Pending, or the job ran while redaction was off |
|---|---|---|
| `GET /jobs/{id}/transcript`, or `?version=redacted` | Redacted version | 409 with the reason |
| `GET /jobs/{id}/transcript?version=original` | 403 | 403 |
| `GET /jobs/{id}/captions` | From the redacted version | 409 |
| `GET /jobs/{id}/nlp` | From the redacted version | 409 |

The original is never served in place of the redacted version. Reading it needs
the policy check in [#28](https://github.com/esploro-group/voicegate/issues/28).
Until then, only people with access to the bucket can read it. A job keeps these
rules if redaction is turned off later.

## When redaction is pending

A job is pending if regulus cannot be reached, times out, answers with anything
but 200 and `allow`, returns a different number of texts, or returns text that
does not match the transcript, or if the redacted version cannot be stored.
Nothing is stored in that case. Pending jobs are not retried yet.

## Limits

- Regulus decides what is personal data. Today `POST /v1/check` looks for IBANs,
  BICs, UK National Insurance numbers, sort codes, account numbers and postcodes,
  and email addresses, in their usual written form. It does not look for card
  numbers, phone numbers, dates of birth or numbers written as words. `completed`
  means that regulus checked the transcript, not that it is free of personal data.
- If regulus runs without its privacy plugin, it allows the text unchanged, and
  voicegate cannot tell that from a transcript without personal data.
- Text is split after `.`, `?` and `!` elements. Whisper keeps punctuation inside
  words, so its text goes to regulus in longer pieces.
- Something said across two sentences or two speakers is not matched.
- Regulus has no phase for stored records yet
  ([regulus#411](https://github.com/esploro-group/regulus/issues/411)). Requests
  use `phase: model_output` without a `target`, so its audit trail records them
  as model output.
- Live transcripts on the WebSocket endpoint are not redacted.
- `voicegate-mcp` does not know about versions yet. It passes on what the API
  returns and still labels it `"redacted": false`.
