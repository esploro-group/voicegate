"""Voicegate Speech-to-Text Python SDK

Client for the voicegate transcription API. The API follows the Rev.ai job API shape.

Example usage:

    from voicegate import VoicegateClient

    client = VoicegateClient("your_api_key")

    # Submit a transcription job
    job = client.submit_job_url("https://example.com/audio.mp3")

    # Wait for completion and get transcript
    transcript = client.get_transcript(job.id, poll=True)
    print(transcript.text)
"""

from .client import VoicegateClient
from .streaming import VoicegateStreamingClient
from .models import (
    Account,
    AccountUsage,
    ModelUsage,
    Job,
    JobStatus,
    Transcript,
    Monologue,
    Element,
    NlpResults,
    SentimentResult,
    NerResult,
    TopicResult,
    SummaryResult,
)
from .errors import (
    VoicegateError,
    AuthenticationError,
    NotFoundError,
    RateLimitError,
    ValidationError,
)

__version__ = "0.1.0"

__all__ = [
    # Clients
    "VoicegateClient",
    "VoicegateStreamingClient",
    # Models
    "Account",
    "AccountUsage",
    "ModelUsage",
    "Job",
    "JobStatus",
    "Transcript",
    "Monologue",
    "Element",
    "NlpResults",
    "SentimentResult",
    "NerResult",
    "TopicResult",
    "SummaryResult",
    # Errors
    "VoicegateError",
    "AuthenticationError",
    "NotFoundError",
    "RateLimitError",
    "ValidationError",
]
