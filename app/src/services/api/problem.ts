import { z } from 'zod';

const ProblemDetailsSchema = z.object({
  type: z.string().optional(),
  title: z.string().optional(),
  status: z.number().optional(),
  detail: z.string().optional(),
  instance: z.string().optional(),
  code: z.string().optional(),
});

export type ProblemDetails = z.infer<typeof ProblemDetailsSchema>;

export class ApiError extends Error {
  constructor(
    public readonly status: number,
    message: string,
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

export class ProblemError extends ApiError {
  constructor(public readonly problem: ProblemDetails) {
    super(
      problem.status ?? 0,
      problem.detail ?? problem.title ?? 'Request failed',
    );
    this.name = 'ProblemError';
  }

  get code() {
    return this.problem.code;
  }
}

/** The request never reached the API (offline, DNS, refused, TLS). Distinct
 * from ApiError so the UI can treat it as a transient, app-wide condition. */
export class NetworkError extends Error {
  constructor(options?: { cause?: unknown }) {
    super('Network request failed', options);
    this.name = 'NetworkError';
  }
}

/** Failures the user can't act on and whose details are not for them: the
 * server was unreachable or broke (5xx). 4xx problems and app-raised errors
 * carry copy meant for the user. */
export function isUnexpectedFailure(cause: unknown): boolean {
  return (
    cause instanceof NetworkError ||
    (cause instanceof ApiError && cause.status >= 500)
  );
}

/** User-facing message for a failure. Unexpected failures and errors without
 * a message get the caller's context-specific fallback, never raw details. */
export function errorMessage(cause: unknown, fallback: string): string {
  return cause instanceof Error && cause.message && !isUnexpectedFailure(cause)
    ? cause.message
    : fallback;
}

export async function errorFromResponse(response: Response): Promise<ApiError> {
  const contentType = response.headers.get('content-type') ?? '';

  if (contentType.toLowerCase().includes('application/problem+json')) {
    try {
      const problem = ProblemDetailsSchema.safeParse(await response.json());

      if (problem.success) return new ProblemError(problem.data);
    } catch {
      /* generic fallback */
    }
  }

  const text = await response.text().catch(() => '');

  return new ApiError(
    response.status,
    text || response.statusText || `Request failed: ${response.status}`,
  );
}
