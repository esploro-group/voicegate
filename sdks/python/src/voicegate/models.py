"""Voicegate SDK data models."""

from datetime import datetime
from enum import Enum
from typing import Any, Optional

from pydantic import BaseModel, Field


class JobStatus(str, Enum):
    """Job status enum."""

    IN_PROGRESS = "in_progress"
    TRANSCRIBED = "transcribed"
    FAILED = "failed"


class JobType(str, Enum):
    """Job type enum."""

    ASYNC = "async"
    STREAM = "stream"


class JobPriority(str, Enum):
    """Job priority levels."""

    REALTIME = "realtime"
    HIGH = "high"
    STANDARD = "standard"
    LOW = "low"
    BATCH = "batch"


class Job(BaseModel):
    """Transcription job model."""

    id: str
    status: JobStatus
    type: JobType = Field(alias="type")
    language: Optional[str] = None
    created_on: datetime
    completed_on: Optional[datetime] = None
    duration_seconds: Optional[float] = None
    media_url: Optional[str] = None
    metadata: Optional[str] = None
    failure: Optional[str] = None
    failure_detail: Optional[str] = None

    model_config = {"populate_by_name": True}

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Job":
        """Create Job from dictionary."""
        return cls.model_validate(data)


class ModelUsage(BaseModel):
    """Usage for one engine and model."""

    engine: str
    model_id: str
    model_revision: Optional[str] = None
    duration_seconds: float
    job_count: int

    # `model_id` and `model_revision` are API field names, not pydantic settings
    model_config = {"protected_namespaces": ()}


class AccountUsage(BaseModel):
    """Audio processed by a tenant (a desk or team)."""

    total_duration_seconds: float
    job_count: int
    by_model: list[ModelUsage] = Field(default_factory=list)

    @property
    def total_hours(self) -> float:
        """Hours of audio transcribed, over all engines and models."""
        return self.total_duration_seconds / 3600.0


class Account(BaseModel):
    """Account information returned by ``GET /account``."""

    email: str
    usage: AccountUsage

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Account":
        """Create Account from dictionary."""
        return cls.model_validate(data)


class ElementType(str, Enum):
    """Transcript element type."""

    TEXT = "text"
    PUNCT = "punct"


class Element(BaseModel):
    """Transcript element (word or punctuation)."""

    type: ElementType
    value: str
    ts: Optional[float] = None
    end_ts: Optional[float] = None
    confidence: Optional[float] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Element":
        """Create Element from dictionary."""
        return cls.model_validate(data)


class Monologue(BaseModel):
    """Speaker monologue segment."""

    speaker: int
    elements: list[Element]

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Monologue":
        """Create Monologue from dictionary."""
        return cls.model_validate(data)


class Transcript(BaseModel):
    """Full transcript model."""

    monologues: list[Monologue]
    detected_language: Optional[str] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Transcript":
        """Create Transcript from dictionary."""
        return cls.model_validate(data)

    @property
    def text(self) -> str:
        """Get plain text representation of transcript."""
        result = []
        current_speaker: Optional[int] = None

        for monologue in self.monologues:
            if current_speaker != monologue.speaker:
                if result:
                    result.append("\n\n")
                result.append(f"Speaker {monologue.speaker}: ")
                current_speaker = monologue.speaker

            for element in monologue.elements:
                result.append(element.value)

        return "".join(result)

    def to_srt(self) -> str:
        """Convert transcript to SRT format."""
        result = []
        index = 1

        for monologue in self.monologues:
            current_segment: list[str] = []
            segment_start: Optional[float] = None
            segment_end: Optional[float] = None

            for element in monologue.elements:
                if element.type == ElementType.TEXT:
                    if segment_start is None:
                        segment_start = element.ts
                    segment_end = element.end_ts
                    current_segment.append(element.value)
                elif element.type == ElementType.PUNCT:
                    current_segment.append(element.value)

                    if element.value in (".", "?", "!"):
                        if segment_start is not None and segment_end is not None:
                            text = "".join(current_segment).strip()
                            result.append(
                                f"{index}\n"
                                f"{self._format_srt_time(segment_start)} --> "
                                f"{self._format_srt_time(segment_end)}\n"
                                f"{text}\n"
                            )
                            index += 1
                        current_segment = []
                        segment_start = None
                        segment_end = None

            # Flush remaining
            if current_segment and segment_start is not None and segment_end is not None:
                text = "".join(current_segment).strip()
                result.append(
                    f"{index}\n"
                    f"{self._format_srt_time(segment_start)} --> "
                    f"{self._format_srt_time(segment_end)}\n"
                    f"{text}\n"
                )
                index += 1

        return "\n".join(result)

    def to_vtt(self) -> str:
        """Convert transcript to WebVTT format."""
        srt = self.to_srt()
        return "WEBVTT\n\n" + srt.replace(",", ".")

    @staticmethod
    def _format_srt_time(seconds: float) -> str:
        """Format seconds to SRT timestamp."""
        total_ms = int(seconds * 1000)
        ms = total_ms % 1000
        total_secs = total_ms // 1000
        secs = total_secs % 60
        total_mins = total_secs // 60
        mins = total_mins % 60
        hours = total_mins // 60
        return f"{hours:02d}:{mins:02d}:{secs:02d},{ms:03d}"


# NLP Models


class SentimentLabel(str, Enum):
    """Sentiment labels."""

    POSITIVE = "positive"
    NEGATIVE = "negative"
    NEUTRAL = "neutral"


class SentimentResult(BaseModel):
    """Sentiment analysis result."""

    label: SentimentLabel
    score: float
    monologue_sentiments: Optional[list[dict[str, Any]]] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "SentimentResult":
        """Create from dictionary."""
        return cls.model_validate(data)


class EntityType(str, Enum):
    """Named entity types."""

    PERSON = "PERSON"
    ORGANIZATION = "ORGANIZATION"
    LOCATION = "LOCATION"
    DATETIME = "DATETIME"
    MONEY = "MONEY"
    PERCENT = "PERCENT"
    PRODUCT = "PRODUCT"
    EVENT = "EVENT"
    OTHER = "OTHER"


class NamedEntity(BaseModel):
    """A named entity."""

    text: str
    entity_type: EntityType
    score: float
    ts: Optional[float] = None
    end_ts: Optional[float] = None
    char_start: int
    char_end: int


class NerResult(BaseModel):
    """NER extraction result."""

    entities: list[NamedEntity]
    entity_counts: dict[str, int]

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "NerResult":
        """Create from dictionary."""
        return cls.model_validate(data)


class Topic(BaseModel):
    """A topic with score and keywords."""

    label: str
    score: float
    keywords: list[str]


class Keyword(BaseModel):
    """A keyword with score."""

    text: str
    score: float


class TopicResult(BaseModel):
    """Topic extraction result."""

    topics: list[Topic]
    keywords: list[Keyword]

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "TopicResult":
        """Create from dictionary."""
        return cls.model_validate(data)


class SummaryType(str, Enum):
    """Summary type."""

    ABSTRACTIVE = "abstractive"
    EXTRACTIVE = "extractive"


class SummaryResult(BaseModel):
    """Summarization result."""

    summary: str
    summary_type: SummaryType
    compression_ratio: float
    word_count: int
    original_word_count: int

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "SummaryResult":
        """Create from dictionary."""
        return cls.model_validate(data)


class NlpResults(BaseModel):
    """Complete NLP analysis results."""

    job_id: str
    sentiment: Optional[SentimentResult] = None
    entities: Optional[NerResult] = None
    topics: Optional[TopicResult] = None
    summary: Optional[SummaryResult] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "NlpResults":
        """Create from dictionary."""
        return cls.model_validate(data)


# Streaming models


class PartialTranscript(BaseModel):
    """Partial (interim) transcript from streaming."""

    ts: float
    end_ts: float
    elements: list[Element]

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "PartialTranscript":
        """Create from dictionary."""
        return cls.model_validate(data)


class FinalTranscript(BaseModel):
    """Final transcript segment from streaming."""

    ts: float
    end_ts: float
    elements: list[Element]
    detected_language: Optional[str] = None

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "FinalTranscript":
        """Create from dictionary."""
        return cls.model_validate(data)

    @property
    def text(self) -> str:
        """Get plain text."""
        return "".join(e.value for e in self.elements)
