/// <reference types="jest" />

import { shouldClearSession } from '@/providers/auth-session-policy';
import { ApiError, ProblemError } from '@/services/api/problem';

describe('shouldClearSession', () => {
  it.each<{ name: string; cause: unknown; expected: boolean }>([
    {
      name: 'clears the session when the profile request returns 401',
      cause: new ApiError(401, 'Unauthorized'),
      expected: true,
    },
    {
      name: 'clears the session when a problem response returns 401',
      cause: new ProblemError({ status: 401, title: 'Unauthorized' }),
      expected: true,
    },
    {
      name: 'keeps the session when the profile request returns 500',
      cause: new ApiError(500, 'Internal Server Error'),
      expected: false,
    },
    {
      name: 'keeps the session when the profile request returns 403',
      cause: new ApiError(403, 'Forbidden'),
      expected: false,
    },
    {
      name: 'keeps the session when the network request fails',
      cause: new TypeError('Network request failed'),
      expected: false,
    },
    {
      name: 'keeps the session on an unexpected error',
      cause: new Error('boom'),
      expected: false,
    },
    {
      name: 'keeps the session when the profile request rejects with a non-error',
      cause: 'offline',
      expected: false,
    },
  ])('$name', ({ cause, expected }) => {
    expect(shouldClearSession(cause)).toBe(expected);
  });
});
