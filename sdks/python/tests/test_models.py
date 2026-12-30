"""Tests for Voicegate SDK models."""

import pytest
from voicegate.models import (
    Account,
    Element,
    ElementType,
    FinalTranscript,
    Job,
    JobStatus,
    JobType,
    Monologue,
    NlpResults,
    PartialTranscript,
    SentimentLabel,
    SentimentResult,
    Transcript,
)


class TestAccount:
    """Tests for the Account model."""

    def test_from_dict(self):
        """Usage totals parse; the removed balance and plan fields are not there."""
        data = {
            "email": "desk@example.com",
            "usage": {
                "total_duration_seconds": 7200.0,
                "job_count": 4,
                "by_model": [
                    {
                        "engine": "tinyasr",
                        "model_id": "en-ru-uk",
                        "model_revision": "abc123",
                        "duration_seconds": 5400.0,
                        "job_count": 3,
                    },
                    {
                        "engine": "whisper",
                        "model_id": "large-v3-turbo",
                        "duration_seconds": 1800.0,
                        "job_count": 1,
                    },
                ],
            },
        }
        account = Account.from_dict(data)
        assert account.email == "desk@example.com"
        assert account.usage.total_hours == 2.0
        assert account.usage.job_count == 4
        assert account.usage.by_model[0].model_revision == "abc123"
        assert account.usage.by_model[1].model_revision is None
        assert not hasattr(account, "balance_seconds")
        assert not hasattr(account, "plan")


class TestJob:
    """Tests for Job model."""

    def test_from_dict(self):
        """Test creating Job from dictionary."""
        data = {
            "id": "job_abc123",
            "status": "in_progress",
            "type": "async",
            "language": "en",
            "created_on": "2024-01-15T10:30:00Z",
        }
        job = Job.from_dict(data)

        assert job.id == "job_abc123"
        assert job.status == JobStatus.IN_PROGRESS
        assert job.type == JobType.ASYNC
        assert job.language == "en"

    def test_completed_job(self):
        """Test job with completion fields."""
        data = {
            "id": "job_xyz789",
            "status": "transcribed",
            "type": "async",
            "created_on": "2024-01-15T10:30:00Z",
            "completed_on": "2024-01-15T10:35:00Z",
            "duration_seconds": 120.5,
        }
        job = Job.from_dict(data)

        assert job.status == JobStatus.TRANSCRIBED
        assert job.duration_seconds == 120.5
        assert job.completed_on is not None

    def test_failed_job(self):
        """Test failed job with error details."""
        data = {
            "id": "job_fail",
            "status": "failed",
            "type": "async",
            "created_on": "2024-01-15T10:30:00Z",
            "failure": "Audio format not supported",
            "failure_detail": "Expected WAV, got unknown format",
        }
        job = Job.from_dict(data)

        assert job.status == JobStatus.FAILED
        assert job.failure == "Audio format not supported"
        assert job.failure_detail is not None


class TestTranscript:
    """Tests for Transcript model."""

    def test_empty_transcript(self):
        """Test empty transcript."""
        transcript = Transcript(monologues=[])
        assert transcript.text == ""

    def test_single_speaker(self):
        """Test transcript with single speaker."""
        transcript = Transcript(
            monologues=[
                Monologue(
                    speaker=0,
                    elements=[
                        Element(type=ElementType.TEXT, value="Hello", ts=0.0, end_ts=0.5),
                        Element(type=ElementType.PUNCT, value=" "),
                        Element(type=ElementType.TEXT, value="world", ts=0.6, end_ts=1.0),
                        Element(type=ElementType.PUNCT, value="."),
                    ],
                )
            ]
        )

        assert "Hello world." in transcript.text
        assert "Speaker 0:" in transcript.text

    def test_multiple_speakers(self):
        """Test transcript with multiple speakers."""
        transcript = Transcript(
            monologues=[
                Monologue(
                    speaker=0,
                    elements=[
                        Element(type=ElementType.TEXT, value="Hi"),
                        Element(type=ElementType.PUNCT, value="."),
                    ],
                ),
                Monologue(
                    speaker=1,
                    elements=[
                        Element(type=ElementType.TEXT, value="Hello"),
                        Element(type=ElementType.PUNCT, value="."),
                    ],
                ),
            ]
        )

        text = transcript.text
        assert "Speaker 0:" in text
        assert "Speaker 1:" in text

    def test_to_srt(self):
        """Test SRT conversion."""
        transcript = Transcript(
            monologues=[
                Monologue(
                    speaker=0,
                    elements=[
                        Element(type=ElementType.TEXT, value="Hello", ts=0.0, end_ts=0.5),
                        Element(type=ElementType.PUNCT, value=" "),
                        Element(type=ElementType.TEXT, value="world", ts=0.6, end_ts=1.0),
                        Element(type=ElementType.PUNCT, value="."),
                    ],
                )
            ]
        )

        srt = transcript.to_srt()
        assert "00:00:00,000" in srt
        assert "00:00:01,000" in srt
        assert "Hello world." in srt

    def test_to_vtt(self):
        """Test WebVTT conversion."""
        transcript = Transcript(
            monologues=[
                Monologue(
                    speaker=0,
                    elements=[
                        Element(type=ElementType.TEXT, value="Test", ts=0.0, end_ts=1.0),
                        Element(type=ElementType.PUNCT, value="."),
                    ],
                )
            ]
        )

        vtt = transcript.to_vtt()
        assert vtt.startswith("WEBVTT")
        assert "." in vtt  # VTT uses . instead of ,

    def test_srt_timestamp_format(self):
        """Test SRT timestamp formatting."""
        assert Transcript._format_srt_time(0.0) == "00:00:00,000"
        assert Transcript._format_srt_time(1.5) == "00:00:01,500"
        assert Transcript._format_srt_time(65.123) == "00:01:05,123"
        assert Transcript._format_srt_time(3661.999) == "01:01:01,999"


class TestNlpResults:
    """Tests for NLP result models."""

    def test_sentiment_result(self):
        """Test sentiment result parsing."""
        data = {
            "label": "positive",
            "score": 0.95,
        }
        result = SentimentResult.from_dict(data)

        assert result.label == SentimentLabel.POSITIVE
        assert result.score == 0.95

    def test_nlp_results_empty(self):
        """Test empty NLP results."""
        data = {"job_id": "job_123"}
        results = NlpResults.from_dict(data)

        assert results.job_id == "job_123"
        assert results.sentiment is None
        assert results.entities is None
        assert results.topics is None
        assert results.summary is None

    def test_nlp_results_full(self):
        """Test full NLP results."""
        data = {
            "job_id": "job_123",
            "sentiment": {
                "label": "positive",
                "score": 0.9,
            },
        }
        results = NlpResults.from_dict(data)

        assert results.job_id == "job_123"
        assert results.sentiment is not None
        assert results.sentiment.label == SentimentLabel.POSITIVE


class TestStreamingModels:
    """Tests for streaming models."""

    def test_partial_transcript(self):
        """Test partial transcript."""
        data = {
            "ts": 0.0,
            "end_ts": 1.0,
            "elements": [
                {"type": "text", "value": "Hello", "ts": 0.0, "end_ts": 0.5},
            ],
        }
        transcript = PartialTranscript.from_dict(data)

        assert transcript.ts == 0.0
        assert transcript.end_ts == 1.0
        assert len(transcript.elements) == 1

    def test_final_transcript(self):
        """Test final transcript."""
        data = {
            "ts": 0.0,
            "end_ts": 2.0,
            "elements": [
                {"type": "text", "value": "Hello"},
                {"type": "punct", "value": " "},
                {"type": "text", "value": "world"},
            ],
            "detected_language": "en",
        }
        transcript = FinalTranscript.from_dict(data)

        assert transcript.detected_language == "en"
        assert transcript.text == "Hello world"
