"""Voicegate synchronous HTTP client."""

import time
from pathlib import Path
from typing import BinaryIO, Optional, Union

import httpx

from .errors import (
    AuthenticationError,
    JobFailedError,
    NotFoundError,
    RateLimitError,
    ValidationError,
    VoicegateError,
)
from .models import (
    Account,
    Job,
    JobPriority,
    NlpResults,
    Transcript,
)


class VoicegateClient:
    """Voicegate Speech-to-Text API client.

    Example:
        >>> client = VoicegateClient("your_api_key")
        >>> job = client.submit_job_url("https://example.com/audio.mp3")
        >>> transcript = client.get_transcript(job.id, poll=True)
        >>> print(transcript.text)
    """

    DEFAULT_BASE_URL = "https://voicegate.internal/speechtotext/v1"
    DEFAULT_TIMEOUT = 60.0
    POLL_INTERVAL = 2.0

    def __init__(
        self,
        api_key: str,
        base_url: Optional[str] = None,
        timeout: float = DEFAULT_TIMEOUT,
    ):
        """Initialize the Voicegate client.

        Args:
            api_key: Your Voicegate API key
            base_url: API base URL (defaults to production)
            timeout: Request timeout in seconds
        """
        self.api_key = api_key
        self.base_url = (base_url or self.DEFAULT_BASE_URL).rstrip("/")
        self._client = httpx.Client(
            base_url=self.base_url,
            headers={
                "Authorization": f"Bearer {api_key}",
                "User-Agent": "voicegate-python/0.1.0",
            },
            timeout=timeout,
        )

    def submit_job_url(
        self,
        url: str,
        *,
        language: str = "en",
        speakers_count: Optional[int] = None,
        skip_diarization: bool = False,
        skip_punctuation: bool = False,
        remove_disfluencies: bool = False,
        filter_profanity: bool = False,
        custom_vocabulary_id: Optional[str] = None,
        callback_url: Optional[str] = None,
        metadata: Optional[str] = None,
        delete_after_seconds: Optional[int] = None,
        priority: JobPriority = JobPriority.STANDARD,
        extract_sentiment: bool = False,
        extract_entities: bool = False,
        extract_topics: bool = False,
        summarize: bool = False,
        summary_max_words: Optional[int] = None,
    ) -> Job:
        """Submit a transcription job from a URL.

        Args:
            url: URL of the audio/video file
            language: ISO 639-1 language code (default: "en")
            speakers_count: Expected number of speakers for diarization
            skip_diarization: Skip speaker diarization
            skip_punctuation: Skip automatic punctuation
            remove_disfluencies: Remove filler words (um, uh)
            filter_profanity: Replace profanity with asterisks
            custom_vocabulary_id: ID of custom vocabulary to use
            callback_url: Webhook URL for completion notification
            metadata: Custom metadata string (max 512 chars)
            delete_after_seconds: Auto-delete after N seconds
            priority: Job priority level
            extract_sentiment: Enable sentiment analysis
            extract_entities: Enable named entity recognition
            extract_topics: Enable topic extraction
            summarize: Enable summarization

        Returns:
            Job: The created job
        """
        payload: dict = {
            "media_url": url,
            "language": language,
            "skip_diarization": skip_diarization,
            "skip_punctuation": skip_punctuation,
            "remove_disfluencies": remove_disfluencies,
            "filter_profanity": filter_profanity,
            "priority": priority.value,
            "extract_sentiment": extract_sentiment,
            "extract_entities": extract_entities,
            "extract_topics": extract_topics,
            "summarize": summarize,
        }

        if speakers_count is not None:
            payload["speakers_count"] = speakers_count
        if custom_vocabulary_id is not None:
            payload["custom_vocabulary_id"] = custom_vocabulary_id
        if callback_url is not None:
            payload["callback_url"] = callback_url
        if metadata is not None:
            payload["metadata"] = metadata
        if delete_after_seconds is not None:
            payload["delete_after_seconds"] = delete_after_seconds
        if summary_max_words is not None:
            payload["summary_max_words"] = summary_max_words

        response = self._client.post("/jobs", json=payload)
        self._handle_error(response)
        return Job.from_dict(response.json())

    def submit_job_file(
        self,
        file: Union[str, Path, BinaryIO],
        *,
        filename: Optional[str] = None,
        content_type: str = "audio/mpeg",
        **kwargs,
    ) -> Job:
        """Submit a transcription job from a local file.

        Args:
            file: File path or file-like object
            filename: Override filename (for file-like objects)
            content_type: MIME type of the audio
            **kwargs: Additional arguments passed to submit_job_url

        Returns:
            Job: The created job
        """
        if isinstance(file, (str, Path)):
            file_path = Path(file)
            with open(file_path, "rb") as f:
                return self._upload_file(f, file_path.name, content_type, **kwargs)
        else:
            name = filename or getattr(file, "name", "audio.mp3")
            return self._upload_file(file, name, content_type, **kwargs)

    def _upload_file(
        self,
        file: BinaryIO,
        filename: str,
        content_type: str,
        **kwargs,
    ) -> Job:
        """Upload file and create job."""
        # Build form data with NLP options
        data = {
            "language": kwargs.get("language", "en"),
            "skip_diarization": str(kwargs.get("skip_diarization", False)).lower(),
            "skip_punctuation": str(kwargs.get("skip_punctuation", False)).lower(),
            "remove_disfluencies": str(kwargs.get("remove_disfluencies", False)).lower(),
            "filter_profanity": str(kwargs.get("filter_profanity", False)).lower(),
            "priority": kwargs.get("priority", JobPriority.STANDARD).value,
            "extract_sentiment": str(kwargs.get("extract_sentiment", False)).lower(),
            "extract_entities": str(kwargs.get("extract_entities", False)).lower(),
            "extract_topics": str(kwargs.get("extract_topics", False)).lower(),
            "summarize": str(kwargs.get("summarize", False)).lower(),
        }

        if kwargs.get("speakers_count"):
            data["speakers_count"] = str(kwargs["speakers_count"])
        if kwargs.get("metadata"):
            data["metadata"] = kwargs["metadata"]

        files = {"media": (filename, file, content_type)}
        response = self._client.post("/jobs", data=data, files=files)
        self._handle_error(response)
        return Job.from_dict(response.json())

    def get_account(self) -> Account:
        """Get the caller's account: contact email and audio processed.

        Returns:
            Account: usage totals for the tenant, by engine and model
        """
        response = self._client.get("/account")
        self._handle_error(response)
        return Account.from_dict(response.json())

    def get_job(self, job_id: str) -> Job:
        """Get job details.

        Args:
            job_id: The job ID

        Returns:
            Job: The job details
        """
        response = self._client.get(f"/jobs/{job_id}")
        self._handle_error(response)
        return Job.from_dict(response.json())

    def list_jobs(
        self,
        limit: int = 100,
        starting_after: Optional[str] = None,
    ) -> list[Job]:
        """List jobs.

        Args:
            limit: Maximum number of jobs to return
            starting_after: Cursor for pagination

        Returns:
            List of jobs
        """
        params: dict = {"limit": limit}
        if starting_after:
            params["starting_after"] = starting_after

        response = self._client.get("/jobs", params=params)
        self._handle_error(response)
        return [Job.from_dict(j) for j in response.json()]

    def delete_job(self, job_id: str) -> None:
        """Delete a job.

        Args:
            job_id: The job ID
        """
        response = self._client.delete(f"/jobs/{job_id}")
        self._handle_error(response)

    def get_transcript(
        self,
        job_id: str,
        poll: bool = False,
        poll_interval: float = POLL_INTERVAL,
    ) -> Transcript:
        """Get transcript for a job.

        Args:
            job_id: The job ID
            poll: If True, poll until job completes
            poll_interval: Seconds between poll requests

        Returns:
            Transcript: The transcript
        """
        if poll:
            self._wait_for_completion(job_id, poll_interval)

        response = self._client.get(
            f"/jobs/{job_id}/transcript",
            headers={"Accept": "application/vnd.rev.transcript.v1.0+json"},
        )
        self._handle_error(response)
        return Transcript.from_dict(response.json())

    def get_transcript_text(
        self,
        job_id: str,
        poll: bool = False,
        poll_interval: float = POLL_INTERVAL,
    ) -> str:
        """Get transcript as plain text.

        Args:
            job_id: The job ID
            poll: If True, poll until job completes
            poll_interval: Seconds between poll requests

        Returns:
            Plain text transcript
        """
        if poll:
            self._wait_for_completion(job_id, poll_interval)

        response = self._client.get(
            f"/jobs/{job_id}/transcript",
            headers={"Accept": "text/plain"},
        )
        self._handle_error(response)
        return response.text

    def get_transcript_srt(
        self,
        job_id: str,
        poll: bool = False,
    ) -> str:
        """Get transcript in SRT format.

        Args:
            job_id: The job ID
            poll: If True, poll until job completes

        Returns:
            SRT formatted transcript
        """
        transcript = self.get_transcript(job_id, poll=poll)
        return transcript.to_srt()

    def get_transcript_vtt(
        self,
        job_id: str,
        poll: bool = False,
    ) -> str:
        """Get transcript in WebVTT format.

        Args:
            job_id: The job ID
            poll: If True, poll until job completes

        Returns:
            WebVTT formatted transcript
        """
        transcript = self.get_transcript(job_id, poll=poll)
        return transcript.to_vtt()

    def get_nlp_results(self, job_id: str, poll: bool = False) -> NlpResults:
        """Get NLP analysis results.

        Args:
            job_id: The job ID
            poll: If True, poll until job completes

        Returns:
            NLP analysis results
        """
        if poll:
            self._wait_for_completion(job_id)

        response = self._client.get(f"/jobs/{job_id}/nlp")
        self._handle_error(response)
        return NlpResults.from_dict(response.json())

    def _wait_for_completion(
        self,
        job_id: str,
        interval: float = POLL_INTERVAL,
    ) -> Job:
        """Poll until job completes.

        Args:
            job_id: The job ID
            interval: Seconds between polls

        Returns:
            The completed job

        Raises:
            JobFailedError: If the job fails
        """
        while True:
            job = self.get_job(job_id)
            if job.status.value != "in_progress":
                if job.status.value == "failed":
                    raise JobFailedError(
                        f"Job {job_id} failed: {job.failure}",
                        job_id=job_id,
                        detail=job.failure_detail,
                    )
                return job
            time.sleep(interval)

    def _handle_error(self, response: httpx.Response) -> None:
        """Handle HTTP error responses."""
        if response.status_code == 401:
            raise AuthenticationError("Invalid API key")
        if response.status_code == 404:
            raise NotFoundError("Resource not found")
        if response.status_code == 429:
            retry_after = response.headers.get("Retry-After")
            raise RateLimitError(
                "Rate limit exceeded",
                retry_after=int(retry_after) if retry_after else None,
            )
        if response.status_code == 400:
            try:
                error_data = response.json()
                raise ValidationError(
                    error_data.get("message", "Validation failed"),
                    field=error_data.get("field"),
                )
            except (ValueError, KeyError):
                raise ValidationError(response.text)
        if response.status_code >= 400:
            raise VoicegateError(
                f"API error: {response.text}",
                status_code=response.status_code,
            )

    def close(self) -> None:
        """Close the HTTP client."""
        self._client.close()

    def __enter__(self) -> "VoicegateClient":
        return self

    def __exit__(self, *args) -> None:
        self.close()
