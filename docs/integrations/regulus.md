# Transcript redaction through regulus

By default voicegate stores and serves transcripts as transcribed. To have
[regulus](https://github.com/esploro-group/regulus) redact them, set these and
restart the API and the worker:

| Variable | Set for | Meaning |
|---|---|---|
| `VOICEGATE_REGULUS_URL` | API and worker | Base URL of the firm's regulus control plane, such as `https://regulus.internal:8787`. Redaction is on when this is set. |
| `VOICEGATE_REGULUS_TIMEOUT_MS` | Worker | Time limit for one transcript. Default `10000`. |
| `VOICEGATE_REGULUS_TOKEN` | Worker | Bearer token of that server, if it needs one. |

**Card numbers need a regulus build that includes
[regulus#446](https://github.com/esploro-group/regulus/pull/446).** An older one
completes the redaction and leaves card numbers in the text. See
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

`GET /jobs/{id}` shows `redaction` as `pending`, `completed` or `failed`. When it
is completed, `redaction_record` holds the evidence:

| Field | Meaning |
|---|---|
| `redactions` | Number of matches by pattern name |
| `audit` | `chain_index`, `event_hash` and `prev_event_hash` of the event on regulus's audit trail. Absent if nothing matched, unless regulus runs with `--audit-allows`. Then it points to the event for the allowed check, which follows the redaction event. |
| `sha256` | SHA-256 of `transcript.redacted.json` |

The SHA-256 of the original is stored as `original_sha256` in
`jobs/<job_id>/metadata.json`, and the API does not return it. The two versions
differ only in the redacted values, so a reader of the redacted version could use
that hash to test guesses for a short one, such as a sort code.

## What is served

| Request | Redaction completed | Pending, failed, or the job ran while redaction was off |
|---|---|---|
| `GET /jobs/{id}/transcript`, or `?version=redacted` | Redacted version | 409 with the reason |
| `GET /jobs/{id}/transcript?version=original` | 403 | 403 |
| `GET /jobs/{id}/captions` | From the redacted version | 409 |
| `GET /jobs/{id}/nlp` | From the redacted version | 409 |

The original is never served in place of the redacted version. Reading it needs
the policy check in [#28](https://github.com/esploro-group/voicegate/issues/28).
Until then, only people with access to the bucket can read it. A job keeps these
rules if redaction is turned off later.

## When redaction fails

An attempt fails if regulus cannot be reached, times out, answers with anything
but 200 and `allow`, returns a different number of texts, or returns text that
does not match the transcript, or if the redacted version cannot be stored.
No redacted version is served in that case. `redaction_detail` gives the reason.

- **`pending`** means that the worker will try again. It waits 30 seconds after
  the first attempt and doubles the wait each time.
- **`failed`** means that there will be no more attempts. That is after 8 attempts,
  which take at least an hour, or if the job could not be put in the retry queue.
  There is no command to redact such a job later yet, so its transcript stays
  refused.

Workers keep pending jobs in the Redis sorted set `queue:redaction:retries`, so
retries survive a restart. If Redis loses its data, pending jobs are not tried
again. Between two transcription jobs, a worker makes at most one retry. If a
worker stops during a retry, or cannot store its outcome, that attempt does not
count, and the job is due again after 15 minutes. The same applies if a retry is
due before the worker that transcribed the job has stored its result.

Workers write the job's `metadata.json` only if it has not changed since they read
it (`If-Match` with its ETag). If an attempt takes longer than 15 minutes and
another worker has stored a newer outcome in the meantime, the late outcome is
dropped and the late worker schedules nothing. The late attempt can still replace
`transcript.redacted.json` and `nlp.json` before that; those two are not written
conditionally yet. An S3-compatible store that answers `NotImplemented` to
`If-Match` gets plain writes, as before, and the worker logs a warning once. A store
that ignores the header writes without the check.

While
`VOICEGATE_REGULUS_URL` is not set in the worker, pending jobs wait. NLP results
are created when redaction completes. The job's webhook is sent after
transcription and does not wait for redaction.

## Limits

- Regulus decides what is personal data. Today `POST /v1/check` looks for payment
  card numbers, IBANs, BICs, UK National Insurance numbers, sort codes, account
  numbers and postcodes, and email addresses, in their usual written form. It does
  not look for phone numbers, dates of birth or numbers written as words.
  `completed` means that regulus checked the transcript, not that it is free of
  personal data.
- A card number is found if its digits are together, in groups of 4-4-4-4 or
  4-6-5, or single digits, with the same space or hyphen throughout. Single digits
  are missed if others come directly before or after them, such as an expiry date
  read out the same way, or if there are commas between them. Groups are usually
  missed if another group of four digits, such as a year, comes directly before
  them. About one in ten other numbers of 13 to 19 digits is redacted as a card
  number too. See
  [regulus's pattern table](https://github.com/esploro-group/regulus/blob/main/documentation/docs/plugins/privacy.md#what-each-built-in-pattern-matches).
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
