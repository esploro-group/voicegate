# Python SDK

Python client for the voicegate transcription API. voicegate runs inside the firm's own cloud tenancy, so the client connects to the firm's own deployment.

Some methods on this page (vocabularies) describe the intended client surface and are not yet in `sdks/python`. [sdks/python/README.md](../../sdks/python/README.md) lists what the client implements today.

## Installation

The SDK is not published to a package registry. Install it from a checkout of this repository:

```bash
pip install ./sdks/python
```

## Quick Start

```python
from voicegate import VoicegateClient

# Initialize client
client = VoicegateClient("your_api_key")

# Transcribe audio file
job = client.submit_job_url("https://example.com/audio.wav")

# Wait for completion
transcript = client.get_transcript(job.id, poll=True)
print(transcript.to_text())
```

## Authentication

```python
import os
from voicegate import VoicegateClient

# From environment variable (recommended)
client = VoicegateClient(os.environ["VOICEGATE_API_KEY"])

# Or directly
client = VoicegateClient("voicegate_tenant123_abc123def456")
```

## Async Transcription

### Submit Job from URL

```python
from voicegate import VoicegateClient

client = VoicegateClient("your_api_key")

# Basic submission
job = client.submit_job_url("https://example.com/audio.wav")
print(f"Job ID: {job.id}")
print(f"Status: {job.status}")

# With options
job = client.submit_job_url(
    "https://example.com/audio.wav",
    language="en",
    speakers_count=2,
    skip_diarization=False,
    remove_disfluencies=True,
    filter_profanity=True,
    callback_url="https://your-webhook.com/callback",
    metadata="call_id=12345",
)
```

### Submit Job from File

```python
# Upload local file
with open("audio.wav", "rb") as f:
    job = client.submit_job_file(f)

# With options
with open("meeting.mp3", "rb") as f:
    job = client.submit_job_file(
        f,
        language="en",
        speakers_count=4,
    )
```

### Check Job Status

```python
# Get job details
job = client.get_job("job_abc123")
print(f"Status: {job.status}")  # in_progress, transcribed, failed
print(f"Duration: {job.duration_seconds} seconds")

# List all jobs
jobs = client.list_jobs(limit=50)
for job in jobs:
    print(f"{job.id}: {job.status}")
```

### Get Transcript

```python
# Get transcript as structured JSON
transcript = client.get_transcript("job_abc123")

# Access monologues and elements
for monologue in transcript.monologues:
    print(f"Speaker {monologue.speaker}:")
    for element in monologue.elements:
        if element.type == "text":
            print(f"  {element.value} ({element.ts:.2f}s - {element.end_ts:.2f}s)")

# Get as plain text
text = client.get_transcript_text("job_abc123")
print(text)

# Get with polling (waits for completion)
transcript = client.get_transcript("job_abc123", poll=True, poll_interval=2)
```

### Get Captions

```python
# Get SRT captions
srt = client.get_transcript_srt("job_abc123")
with open("captions.srt", "w") as f:
    f.write(srt)

# Get VTT captions
vtt = client.get_transcript_vtt("job_abc123")
```

### Delete Job

```python
# Delete completed job
client.delete_job("job_abc123")
```

## Real-time Streaming

```python
import asyncio
from voicegate import VoicegateStreamingClient
from voicegate.models import FinalTranscript

async def main():
    client = VoicegateStreamingClient("your_api_key")

    async def audio_chunks():
        with open("audio.raw", "rb") as f:
            while chunk := f.read(4096):
                yield chunk

    async for message in client.stream(
        audio_chunks(),
        language="en",
        content_type="audio/x-raw;encoding=signed-integer;bits=16;rate=16000;channels=1",
    ):
        text = "".join(element.value for element in message.elements)
        if isinstance(message, FinalTranscript):
            print(f"Final: {text}")
        else:
            print(f"Partial: {text}", end="\r")

asyncio.run(main())
```

### Streaming with Microphone (PyAudio)

```python
import asyncio
import pyaudio
from voicegate import VoicegateStreamingClient
from voicegate.models import FinalTranscript

async def stream_from_microphone():
    client = VoicegateStreamingClient("your_api_key")

    # Initialize PyAudio
    p = pyaudio.PyAudio()
    mic = p.open(
        format=pyaudio.paInt16,
        channels=1,
        rate=16000,
        input=True,
        frames_per_buffer=1024,
    )

    async def audio_chunks():
        while True:
            yield mic.read(1024, exception_on_overflow=False)

    try:
        async for message in client.stream(audio_chunks(), language="en"):
            text = "".join(element.value for element in message.elements)
            if isinstance(message, FinalTranscript):
                print(f"\n>> {text}")
            else:
                print(f"   {text}", end="\r")
    except KeyboardInterrupt:
        pass
    finally:
        mic.stop_stream()
        mic.close()
        p.terminate()

asyncio.run(stream_from_microphone())
```

## Custom Vocabulary

The vocabulary methods on this page are planned and are not in `sdks/python` yet (issue #10).

```python
# Create vocabulary (planned)
vocab = client.create_vocabulary(
    phrases=["voicegate", "SONIA", "gilt", "MiFID"]
)
print(f"Vocabulary ID: {vocab.id}")

# Use vocabulary in job
job = client.submit_job_url(
    "https://example.com/audio.wav",
    custom_vocabulary_id=vocab.id,
)

# List vocabularies (planned)
vocabs = client.list_vocabularies()

# Delete vocabulary (planned)
client.delete_vocabulary(vocab.id)
```

## Account and Usage

`get_account()` returns the tenant's contact email and the audio it has processed, in total and per ASR engine and model. There is no balance: a job is never refused for the amount of audio already processed.

```python
account = client.get_account()
print(f"Email: {account.email}")
print(f"Audio processed: {account.usage.total_hours:.2f} hours in {account.usage.job_count} jobs")
for model in account.usage.by_model:
    print(f"  {model.engine} {model.model_id}: {model.duration_seconds / 3600:.2f} hours")
```

## Error Handling

```python
from voicegate import VoicegateClient, VoicegateError

client = VoicegateClient("your_api_key")

try:
    job = client.get_job("job_nonexistent")
except VoicegateError as e:
    print(f"Message: {e.message}")
    if e.status_code is not None:
        print(f"Status code: {e.status_code}")

# Specific error types
from voicegate.errors import (
    AuthenticationError,
    NotFoundError,
    RateLimitError,
)

try:
    job = client.submit_job_url("https://example.com/audio.wav")
except AuthenticationError:
    print("Invalid API key")
except RateLimitError:
    print("Too many requests, please wait")
```

## Using an existing Rev.ai-style client

The REST API follows the Rev.ai job API shape, so a client written for that API can point at a voicegate deployment by changing its base URL and using a voicegate API key:

```python
from rev_ai import apiclient

client = apiclient.RevAiAPIClient("your_voicegate_api_key")
client.base_url = "https://voicegate.internal/speechtotext/v1"
```

Only the endpoints listed in [docs/api-specification.yaml](../api-specification.yaml) are implemented.

## Configuration

```python
from voicegate import VoicegateClient

# Base URL of the firm's deployment
client = VoicegateClient(
    "your_api_key",
    base_url="https://voicegate.internal/speechtotext/v1"
)

# Custom timeout
client = VoicegateClient(
    "your_api_key",
    timeout=60,  # seconds
)

# Polling interval is passed to the call that waits for completion
transcript = client.get_transcript("job_abc123", poll=True, poll_interval=2)
```

## Type Hints

The SDK is fully typed for IDE autocomplete and type checking:

```python
from voicegate import VoicegateClient, Job, Transcript

client: VoicegateClient = VoicegateClient("your_api_key")
job: Job = client.submit_job_url("https://example.com/audio.wav")
transcript: Transcript = client.get_transcript(job.id, poll=True)
```
