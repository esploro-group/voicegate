# Voicegate Node.js SDK

Node.js client for the voicegate transcription API. voicegate runs inside the firm's own cloud tenancy, so the client connects to the firm's own deployment.

The REST API follows the Rev.ai job API shape, so clients written for that API can also point at voicegate by changing the base URL.

## Installation

The SDK is not published to a package registry. Build it from a checkout of this repository:

```bash
cd sdks/node
npm install
npm run build
```

Then depend on it by path, for example `npm install /path/to/voicegate/sdks/node`.

## Quick Start

### Async Transcription

```typescript
import { VoicegateClient } from 'voicegate-node-sdk';

const client = new VoicegateClient('your_api_key');

// Submit a job from URL
const job = await client.submitJobUrl('https://example.com/audio.mp3', {
  language: 'en',
  speakersCount: 2,
  removeDisfluencies: true,
});

console.log(`Job submitted: ${job.id}`);

// Get transcript (with polling)
const transcript = await client.getTranscript(job.id, { poll: true });
console.log(transcript.monologues);
```

### File Upload

```typescript
// From file path
const job = await client.submitJobFile('/path/to/audio.wav', {
  language: 'en',
});

// From Buffer
const buffer = fs.readFileSync('/path/to/audio.mp3');
const job = await client.submitJobFile(buffer);

// From ReadStream
const stream = fs.createReadStream('/path/to/audio.wav');
const job = await client.submitJobFile(stream);
```

### Real-time Streaming

```typescript
import { VoicegateStreamingClient } from 'voicegate-node-sdk';

const client = new VoicegateStreamingClient('your_api_key');

const stream = await client.stream({
  language: 'en',
  contentType: 'audio/x-raw;encoding=signed-integer;bits=16;rate=16000;endianness=1234',
});

stream.on('connected', (sessionId) => {
  console.log(`Connected: ${sessionId}`);
});

stream.on('partial', (transcript) => {
  console.log('Partial:', transcript.text);
});

stream.on('final', (transcript) => {
  console.log('Final:', transcript.text);
});

stream.on('error', (error) => {
  console.error('Error:', error);
});

// Send audio chunks
audioSource.on('data', (chunk) => stream.sendAudio(chunk));
audioSource.on('end', () => stream.end());
```

### Custom Vocabulary

```typescript
// Create vocabulary
const vocab = await client.createVocabulary({
  phrases: ['TensorFlow', 'Kubernetes', 'microservices'],
  metadata: 'tech_terms',
});

// Use in transcription
const job = await client.submitJobUrl('https://example.com/tech-talk.mp3', {
  customVocabularyId: vocab.id,
});
```

### Captions

```typescript
// Get SRT captions
const srt = await client.getCaptions(job.id, { format: 'srt' });

// Get VTT captions
const vtt = await client.getCaptions(job.id, { format: 'vtt' });
```

## Error Handling

```typescript
import {
  VoicegateClient,
  AuthenticationError,
  NotFoundError,
  RateLimitError,
  JobFailedError,
} from 'voicegate-node-sdk';

try {
  const transcript = await client.getTranscript('invalid_job_id');
} catch (error) {
  if (error instanceof NotFoundError) {
    console.error('Job not found');
  } else if (error instanceof AuthenticationError) {
    console.error('Invalid API key');
  } else if (error instanceof RateLimitError) {
    console.error(`Rate limited. Retry after ${error.retryAfter} seconds`);
  } else if (error instanceof JobFailedError) {
    console.error(`Job failed: ${error.message}`);
  } else {
    throw error;
  }
}
```

## API Reference

### VoicegateClient

| Method | Description |
|--------|-------------|
| `submitJobUrl(url, options?)` | Submit transcription job from URL |
| `submitJobFile(input, options?)` | Submit transcription job from file |
| `getJob(jobId)` | Get job details |
| `listJobs(options?)` | List all jobs |
| `deleteJob(jobId)` | Delete a job |
| `getTranscript(jobId, options?)` | Get transcript (with optional polling) |
| `getTranscriptText(jobId)` | Get transcript as plain text |
| `getCaptions(jobId, options?)` | Get captions (SRT/VTT) |
| `createVocabulary(options)` | Create custom vocabulary |
| `listVocabularies()` | List vocabularies |
| `deleteVocabulary(vocabId)` | Delete vocabulary |
| `getAccount()` | Contact email and audio processed, by engine and model |

### VoicegateStreamingClient

| Method | Description |
|--------|-------------|
| `stream(options?)` | Create streaming session |

### StreamSession

| Method/Event | Description |
|--------------|-------------|
| `sendAudio(chunk)` | Send audio data |
| `end()` | Signal end of audio |
| `close()` | Close connection |
| `on('connected', fn)` | Connection established |
| `on('partial', fn)` | Interim result received |
| `on('final', fn)` | Final result received |
| `on('error', fn)` | Error occurred |
| `on('close', fn)` | Connection closed |

## License

Apache-2.0
