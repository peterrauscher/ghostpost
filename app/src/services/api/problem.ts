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
