/**
 * API Result Infrastructure
 *
 * Discriminated union type for API responses, matching Rust backend structure.
 * Provides type-safe error handling and standardized error format.
 */

import { ErrorCode } from './errorCodes';

/**
 * Structured error from the backend. Errors that never reached a command
 * (Tauri's own rejections, renderer exceptions) are carried as `UNKNOWN`.
 */
export type ApiError = import('../../lib/bindings').ApiError;

/**
 * Success result wrapping data payload
 */
export interface ApiSuccess<T> {
  ok: true;
  data: T;
}

/**
 * Error result wrapping error details
 */
export interface ApiFailure {
  ok: false;
  error: string;
  details?: ApiError;
}

/**
 * Discriminated union for all API responses
 *
 * Usage:
 * ```typescript
 * const result: ApiResult<User> = await apiCall(...);
 * if (result.ok) {
 *   console.log(result.data.name); // Type-safe access
 * } else {
 *   console.error(result.details?.code); // Type-safe error handling
 * }
 * ```
 */
export type ApiResult<T> = ApiSuccess<T> | ApiFailure;

/**
 * Type guard to check if an ApiResult is successful
 */
export function isSuccess<T>(result: ApiResult<T>): result is ApiSuccess<T> {
  return result.ok === true;
}

/**
 * Type guard to check if an ApiResult is a failure
 */
export function isFailure<T>(result: ApiResult<T>): result is ApiFailure {
  return result.ok === false;
}

/**
 * A failed call as an `Error` crossing a promise-based boundary: the backend's
 * message, its code, and its own text for Details when it gave any. Every
 * failure becomes this one shape, so whoever shows it reads it one way.
 */
export class ApiRequestError extends Error {
  readonly code: ErrorCode;
  declare readonly details?: string;

  constructor({ code, message, details }: ApiError) {
    super(message);
    this.name = code;
    this.code = code;
    if (details) this.details = details;
  }

  /** The error a failed call carries: its message, with the code and text its structured error gives. */
  static of({ error, details }: ApiFailure): ApiRequestError {
    return new ApiRequestError({ code: details?.code ?? ErrorCode.UNKNOWN, message: error, details: details?.details ?? null });
  }
}

export function unwrapApiResult<T>(result: ApiResult<T>): T {
  if (!result.ok) throw ApiRequestError.of(result);
  return result.data;
}
