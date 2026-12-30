/**
 * Specific error classes for Voicegate SDK
 */

import { VoicegateError, VoicegateErrorOptions } from './base';

/**
 * Authentication error (401)
 * Thrown when API key is missing, invalid, or expired
 */
export class AuthenticationError extends VoicegateError {
  constructor(message = 'Invalid or missing API key') {
    super('unauthorized', message, { statusCode: 401 });
    this.name = 'AuthenticationError';
  }
}

/**
 * Not found error (404)
 * Thrown when a requested resource doesn't exist
 */
export class NotFoundError extends VoicegateError {
  constructor(resource = 'Resource') {
    super('not_found', `${resource} not found`, { statusCode: 404 });
    this.name = 'NotFoundError';
  }
}

/**
 * Bad request error (400)
 * Thrown when request parameters are invalid
 */
export class BadRequestError extends VoicegateError {
  constructor(message: string, details?: unknown) {
    super('bad_request', message, { statusCode: 400, details });
    this.name = 'BadRequestError';
  }
}

/**
 * Conflict error (409)
 * Thrown when an operation conflicts with current state
 */
export class ConflictError extends VoicegateError {
  constructor(message: string) {
    super('conflict', message, { statusCode: 409 });
    this.name = 'ConflictError';
  }
}

/**
 * Rate limit error (429)
 * Thrown when API rate limit is exceeded
 */
export class RateLimitError extends VoicegateError {
  /** Seconds until rate limit resets */
  readonly retryAfter?: number;

  constructor(retryAfter?: number) {
    const message = retryAfter
      ? `Rate limit exceeded. Retry after ${retryAfter} seconds.`
      : 'Rate limit exceeded.';
    super('rate_limited', message, { statusCode: 429 });
    this.name = 'RateLimitError';
    this.retryAfter = retryAfter;
  }
}

/**
 * Timeout error
 * Thrown when an operation times out
 */
export class TimeoutError extends VoicegateError {
  constructor(operation: string) {
    super('timeout', `${operation} timed out`);
    this.name = 'TimeoutError';
  }
}

/**
 * Job failed error
 * Thrown when a transcription job fails
 */
export class JobFailedError extends VoicegateError {
  /** Job ID that failed */
  readonly jobId: string;

  /** Detailed failure information */
  readonly failureDetail?: string;

  constructor(jobId: string, message: string, failureDetail?: string) {
    super('job_failed', message, { details: { jobId, failureDetail } });
    this.name = 'JobFailedError';
    this.jobId = jobId;
    this.failureDetail = failureDetail;
  }
}

/**
 * Create appropriate error from HTTP response
 */
export function createErrorFromResponse(
  status: number,
  body: { error?: string; message?: string; details?: unknown }
): VoicegateError {
  const message = body.message || 'Unknown error';

  switch (status) {
    case 400:
      return new BadRequestError(message, body.details);
    case 401:
      return new AuthenticationError(message);
    case 404:
      return new NotFoundError(message);
    case 409:
      return new ConflictError(message);
    case 429:
      return new RateLimitError();
    default:
      return new VoicegateError(
        body.error || 'internal_error',
        message,
        { statusCode: status, details: body.details }
      );
  }
}
