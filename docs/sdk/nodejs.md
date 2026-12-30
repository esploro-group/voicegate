# Node.js SDK

Node.js client for the voicegate transcription API. voicegate runs inside the firm's own cloud tenancy, so the client connects to the firm's own deployment.

## Installation

The SDK is not published to a package registry. Build it from `sdks/node` in this repository (see [sdks/node/README.md](../../sdks/node/README.md)) and depend on it by path. The examples below import it as `voicegate-node-sdk`, the package name in `sdks/node/package.json`.

## Quick Start

```javascript
const { VoicegateClient } = require('voicegate-node-sdk');

// Initialize client
const client = new VoicegateClient('your_api_key');

// Transcribe audio file
async function main() {
  const job = await client.submitJobUrl('https://example.com/audio.wav');
  const transcript = await client.getTranscript(job.id, { poll: true });
  console.log(transcript.toText());
}

main();
```

## Authentication

```javascript
const { VoicegateClient } = require('voicegate-node-sdk');

// From environment variable (recommended)
const client = new VoicegateClient(process.env.VOICEGATE_API_KEY);

// Or directly
const client = new VoicegateClient('voicegate_tenant123_abc123def456');
```

## Async Transcription

### Submit Job from URL

```javascript
const { VoicegateClient } = require('voicegate-node-sdk');

const client = new VoicegateClient('your_api_key');

// Basic submission
const job = await client.submitJobUrl('https://example.com/audio.wav');
console.log(`Job ID: ${job.id}`);
console.log(`Status: ${job.status}`);

// With options
const job = await client.submitJobUrl('https://example.com/audio.wav', {
  language: 'en',
  speakersCount: 2,
  skipDiarization: false,
  removeDisfluencies: true,
  filterProfanity: true,
  callbackUrl: 'https://your-webhook.com/callback',
  metadata: 'call_id=12345'
});
```

### Submit Job from File

```javascript
const fs = require('fs');

// Upload local file
const audioStream = fs.createReadStream('audio.wav');
const job = await client.submitJobFile(audioStream);

// With options
const job = await client.submitJobFile(
  fs.createReadStream('meeting.mp3'),
  {
    language: 'en',
    speakersCount: 4
  }
);
```

### Check Job Status

```javascript
// Get job details
const job = await client.getJob('job_abc123');
console.log(`Status: ${job.status}`); // in_progress, transcribed, failed
console.log(`Duration: ${job.durationSeconds} seconds`);

// List all jobs
const jobs = await client.listJobs({ limit: 50 });
for (const job of jobs) {
  console.log(`${job.id}: ${job.status}`);
}
```

### Get Transcript

```javascript
// Get transcript as structured JSON
const transcript = await client.getTranscript('job_abc123');

// Access monologues and elements
for (const monologue of transcript.monologues) {
  console.log(`Speaker ${monologue.speaker}:`);
  for (const element of monologue.elements) {
    if (element.type === 'text') {
      console.log(`  ${element.value} (${element.ts.toFixed(2)}s - ${element.endTs.toFixed(2)}s)`);
    }
  }
}

// Get as plain text
const text = await client.getTranscriptText('job_abc123');
console.log(text);

// Get with polling (waits for completion)
const transcript = await client.getTranscript('job_abc123', {
  poll: true,
  pollInterval: 2000 // milliseconds
});
```

### Get Captions

```javascript
const fs = require('fs');

// Get SRT captions
const srt = await client.getCaptions('job_abc123', { format: 'srt' });
fs.writeFileSync('captions.srt', srt);

// Get VTT captions
const vtt = await client.getCaptions('job_abc123', { format: 'vtt' });
fs.writeFileSync('captions.vtt', vtt);
```

### Delete Job

```javascript
// Delete completed job
await client.deleteJob('job_abc123');
```

## Real-time Streaming

```javascript
const { VoicegateStreamingClient } = require('voicegate-node-sdk');
const fs = require('fs');

async function main() {
  const client = new VoicegateStreamingClient('your_api_key');

  // Connect to streaming endpoint
  const stream = await client.stream({
    language: 'en',
    contentType: 'audio/x-raw;layout=interleaved;rate=16000;format=S16LE;channels=1'
  });

  console.log(`Session ID: ${stream.sessionId}`);

  // Handle transcripts
  stream.on('partial', (message) => {
    console.log(`Partial: ${message.text}`);
  });

  stream.on('final', (message) => {
    console.log(`Final: ${message.text}`);
  });

  stream.on('error', (error) => {
    console.error(`Error: ${error.message}`);
  });

  // Send audio chunks
  const audioStream = fs.createReadStream('audio.raw', {
    highWaterMark: 4096
  });

  for await (const chunk of audioStream) {
    await stream.sendAudio(chunk);
    await new Promise(resolve => setTimeout(resolve, 10)); // Rate limit
  }

  // End stream and wait for final results
  await stream.end();
}

main();
```

### Streaming with Microphone (Node.js)

```javascript
const { VoicegateStreamingClient } = require('voicegate-node-sdk');
const recorder = require('node-record-lpcm16');

async function streamFromMicrophone() {
  const client = new VoicegateStreamingClient('your_api_key');

  const stream = await client.stream({
    language: 'en',
    contentType: 'audio/x-raw;layout=interleaved;rate=16000;format=S16LE;channels=1'
  });

  // Handle transcripts
  stream.on('partial', (message) => {
    process.stdout.write(`\r   ${message.text}`);
  });

  stream.on('final', (message) => {
    console.log(`\n>> ${message.text}`);
  });

  // Start recording
  const recording = recorder.record({
    sampleRate: 16000,
    channels: 1,
    encoding: 'signed-integer',
    endian: 'little',
    bitDepth: 16
  });

  console.log('Recording... Press Ctrl+C to stop.');

  recording.stream().on('data', async (chunk) => {
    await stream.sendAudio(chunk);
  });

  // Handle Ctrl+C
  process.on('SIGINT', async () => {
    recording.stop();
    await stream.end();
    process.exit();
  });
}

streamFromMicrophone();
```

## Custom Vocabulary

```javascript
// Create vocabulary
const vocab = await client.createVocabulary({
  phrases: ['Voicegate', 'Distil-Whisper', 'ASR', 'Anthropic']
});
console.log(`Vocabulary ID: ${vocab.id}`);

// Use vocabulary in job
const job = await client.submitJobUrl('https://example.com/audio.wav', {
  customVocabularyId: vocab.id
});

// Or use inline vocabulary
const job = await client.submitJobUrl('https://example.com/audio.wav', {
  customVocabularies: [
    { phrases: ['Voicegate', 'Distil-Whisper'] }
  ]
});

// List vocabularies
const vocabs = await client.listVocabularies();

// Delete vocabulary
await client.deleteVocabulary(vocab.id);
```

## Account and Usage

`getAccount()` returns the tenant's contact email and the audio it has processed, in total and per ASR engine and model. There is no balance: a job is never refused for the amount of audio already processed.

```javascript
const account = await client.getAccount();
console.log(`Email: ${account.email}`);
const hours = account.usage.totalDurationSeconds / 3600;
console.log(`Audio processed: ${hours.toFixed(2)} hours in ${account.usage.jobCount} jobs`);
for (const model of account.usage.byModel) {
  console.log(`  ${model.engine} ${model.modelId}: ${(model.durationSeconds / 3600).toFixed(2)} hours`);
}
```

## Error Handling

```javascript
const {
  VoicegateClient,
  VoicegateError,
  AuthenticationError,
  NotFoundError,
  RateLimitError
} = require('voicegate-node-sdk');

const client = new VoicegateClient('your_api_key');

try {
  const job = await client.getJob('job_nonexistent');
} catch (error) {
  if (error instanceof NotFoundError) {
    console.log('Job not found');
  } else if (error instanceof AuthenticationError) {
    console.log('Invalid API key');
  } else if (error instanceof RateLimitError) {
    console.log('Too many requests, please wait');
  } else if (error instanceof VoicegateError) {
    console.log(`Error: ${error.error}`);
    console.log(`Message: ${error.message}`);
    if (error.details) {
      console.log(`Details: ${JSON.stringify(error.details)}`);
    }
  } else {
    throw error;
  }
}
```

## Using an existing Rev.ai-style client

The REST API follows the Rev.ai job API shape, so a client written for that API can point at a voicegate deployment by changing its base URL and using a voicegate API key:

```javascript
const { RevAiApiClient } = require('revai-node-sdk');

const client = new RevAiApiClient('your_voicegate_api_key');
client.apiHandler.baseUrl = 'https://voicegate.internal/speechtotext/v1';
```

Only the endpoints listed in [docs/api-specification.yaml](../api-specification.yaml) are implemented.

## TypeScript Support

The SDK includes TypeScript definitions:

```typescript
import { VoicegateClient, Job, Transcript, JobOptions } from 'voicegate-node-sdk';

const client: VoicegateClient = new VoicegateClient('your_api_key');

const options: JobOptions = {
  language: 'en',
  speakersCount: 2
};

const job: Job = await client.submitJobUrl('https://example.com/audio.wav', options);
const transcript: Transcript = await client.getTranscript(job.id, { poll: true });
```

## Configuration

```javascript
const { VoicegateClient } = require('voicegate-node-sdk');

// Base URL of the firm's deployment
const client = new VoicegateClient('your_api_key', {
  baseUrl: 'https://voicegate.internal/speechtotext/v1'
});

// Custom timeouts
const client = new VoicegateClient('your_api_key', {
  timeout: 60000, // milliseconds
  pollInterval: 2000 // milliseconds for getTranscript({ poll: true })
});

// Custom HTTP agent (for proxies, etc.)
const https = require('https');
const agent = new https.Agent({
  keepAlive: true,
  maxSockets: 10
});

const client = new VoicegateClient('your_api_key', {
  httpAgent: agent
});
```
