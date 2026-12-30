# Voicegate Python SDK

Python client for the voicegate transcription API. voicegate runs inside the firm's own cloud tenancy, so the client connects to the firm's own deployment.

The REST API follows the Rev.ai job API shape, so clients written for that API can also point at voicegate by changing the base URL.

## Installation

The SDK is not published to a package registry. Install it from a checkout of this repository:

```bash
pip install ./sdks/python
```

## Quick Start

### Async Transcription

```python
from voicegate import VoicegateClient

# Initialize client
client = VoicegateClient(
    "your_api_key",
    base_url="https://voicegate.internal/speechtotext/v1",  # the firm's deployment
)

# Submit a job from URL
job = client.submit_job_url("https://example.com/audio.mp3")
print(f"Job ID: {job.id}")

# Wait for completion and get transcript
transcript = client.get_transcript(job.id, poll=True)
print(transcript.text)

# Or get specific formats
srt = client.get_transcript_srt(job.id)
vtt = client.get_transcript_vtt(job.id)
```

### Upload Local File

```python
job = client.submit_job_file("recording.mp3")
transcript = client.get_transcript(job.id, poll=True)
```

### NLP Features

```python
# Enable NLP analysis when submitting
job = client.submit_job_url(
    "https://example.com/audio.mp3",
    extract_sentiment=True,
    extract_entities=True,
    extract_topics=True,
    summarize=True,
)

# Get NLP results
nlp = client.get_nlp_results(job.id, poll=True)

if nlp.sentiment:
    print(f"Sentiment: {nlp.sentiment.label} ({nlp.sentiment.score})")

if nlp.entities:
    for entity in nlp.entities.entities:
        print(f"{entity.text} ({entity.entity_type})")

if nlp.summary:
    print(f"Summary: {nlp.summary.summary}")
```

### Real-time Streaming

```python
import asyncio
from voicegate import VoicegateStreamingClient

async def transcribe_microphone():
    client = VoicegateStreamingClient("your_api_key")

    async def audio_generator():
        # Yield audio chunks from your source
        # Audio should be 16-bit PCM at 16kHz
        while recording:
            chunk = get_audio_chunk()
            yield chunk

    async for result in client.stream(audio_generator()):
        if hasattr(result, 'detected_language'):  # Final
            print(f"Final: {result.text}")
        else:  # Partial
            print(f"Partial: {result.text}", end='\r')

asyncio.run(transcribe_microphone())
```

## API Reference

### VoicegateClient

Main client for async (batch) transcription.

#### Methods

- `submit_job_url(url, **options)` - Submit job from URL
- `submit_job_file(file, **options)` - Submit job from file
- `get_account()` - Contact email and audio processed, by engine and model
- `get_job(job_id)` - Get job details
- `list_jobs(limit, starting_after)` - List jobs
- `delete_job(job_id)` - Delete a job
- `get_transcript(job_id, poll)` - Get transcript object
- `get_transcript_text(job_id, poll)` - Get plain text
- `get_transcript_srt(job_id, poll)` - Get SRT format
- `get_transcript_vtt(job_id, poll)` - Get WebVTT format
- `get_nlp_results(job_id, poll)` - Get NLP analysis

#### Job Options

| Option | Type | Default | Description |
|--------|------|---------|-------------|
| `language` | str | "en" | ISO 639-1 language code |
| `speakers_count` | int | None | Expected speakers for diarization |
| `skip_diarization` | bool | False | Skip speaker identification |
| `skip_punctuation` | bool | False | Skip auto-punctuation |
| `remove_disfluencies` | bool | False | Remove "um", "uh", etc. |
| `filter_profanity` | bool | False | Replace profanity |
| `custom_vocabulary_id` | str | None | Custom vocabulary ID |
| `callback_url` | str | None | Webhook URL |
| `metadata` | str | None | Custom metadata (max 512 chars) |
| `priority` | JobPriority | STANDARD | Job priority |
| `extract_sentiment` | bool | False | Enable sentiment analysis |
| `extract_entities` | bool | False | Enable NER |
| `extract_topics` | bool | False | Enable topic extraction |
| `summarize` | bool | False | Enable summarization |

### VoicegateStreamingClient

Client for real-time streaming transcription.

#### Methods

- `stream(audio_source, **options)` - Stream audio and yield transcripts
- `stream_with_callbacks(audio_source, on_partial, on_final, **options)` - Stream with callbacks

## Error Handling

```python
from voicegate import VoicegateClient
from voicegate.errors import (
    AuthenticationError,
    NotFoundError,
    RateLimitError,
    ValidationError,
    JobFailedError,
)

client = VoicegateClient("your_api_key")

try:
    transcript = client.get_transcript("job_invalid", poll=True)
except AuthenticationError:
    print("Invalid API key")
except NotFoundError:
    print("Job not found")
except RateLimitError as e:
    print(f"Rate limited, retry after {e.retry_after}s")
except JobFailedError as e:
    print(f"Job failed: {e.message}")
    print(f"Detail: {e.detail}")
```

## Development

```bash
# Install dev dependencies
pip install -e ".[dev]"

# Run tests
pytest

# Run linter
ruff check .

# Run type checker
mypy src/
```

## License

Apache-2.0
