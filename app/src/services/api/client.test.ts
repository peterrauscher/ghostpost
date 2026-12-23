/// <reference types="jest" />

/**
 * Transport contracts: 204 handling, RFC7807 problem+json, and
 * single-flight refresh under concurrent 401s.
 *
 * The client factory takes platform and token-store dependencies, so these
 * cases run against fakes without mocking modules or reloading the module graph.
 */

import { createApiClient } from './client-core';
import {
  ApiError,
  errorMessage,
  isUnexpectedFailure,
  NetworkError,
  ProblemError,
} from './problem';

const API_URL = 'https://api.test.ghostpost.local';

type JsonValue =
  | string
  | number
  | boolean
  | null
  | JsonValue[]
  | { [key: string]: JsonValue };

function jsonResponse(
  status: number,
  body: JsonValue,
  headers: Record<string, string> = {},
): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json', ...headers },
  });
}

function emptyResponse(
  status: number,
  headers: Record<string, string> = {},
): Response {
  return new Response(null, { status, headers });
}

function textResponse(
  status: number,
  text: string,
  headers: Record<string, string> = {},
): Response {
  return new Response(text, { status, headers });
}

type FetchImpl = (
  input: RequestInfo | URL,
  init?: RequestInit,
) => Promise<Response>;

function loadClient(
  platformOs: 'web' | 'ios' = 'ios',
  fetchImpl: FetchImpl = async () => emptyResponse(500),
) {
  let token: string | null = null;

  const fetchMock = jest.fn<
    Promise<Response>,
    [RequestInfo | URL, RequestInit?]
  >();

  fetchMock.mockImplementation(fetchImpl);

  const client = createApiClient({
    baseUrl: API_URL,
    platform: platformOs,
    getBearerToken: async () => token,
    setBearerToken: async (next) => {
      token = next;
    },
    fetch: fetchMock,
  });

  return {
    apiRequest: client.apiRequest,
    fetchMock,
    setToken: (next: string | null) => {
      token = next;
    },
  };
}

describe('api client transport', () => {
  it('returns undefined for 204 No Content without parsing a body', async () => {
    const { apiRequest, fetchMock } = loadClient();
    fetchMock.mockResolvedValue(emptyResponse(204));

    await expect(
      apiRequest<void>('/v1/auth/logout', { method: 'POST' }),
    ).resolves.toBeUndefined();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(String(fetchMock.mock.calls[0]?.[0])).toBe(
      `${API_URL}/v1/auth/logout`,
    );
  });

  it('parses application/problem+json into ProblemError with status and detail', async () => {
    const { apiRequest, fetchMock } = loadClient();

    const problemBody = {
      type: 'https://ghostpost.local/problems/conflict',
      title: 'Conflict',
      status: 409,
      detail: 'onboarding revision mismatch',
      code: 'onboarding_revision_conflict',
    };

    fetchMock.mockResolvedValue(
      jsonResponse(409, problemBody, {
        'Content-Type': 'application/problem+json',
      }),
    );

    let caught: unknown;

    try {
      await apiRequest('/v1/me/onboarding');
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(ProblemError);

    if (!(caught instanceof ProblemError))
      throw new Error('Expected ProblemError');

    expect(caught.status).toBe(409);
    expect(caught.message).toBe('onboarding revision mismatch');
    expect(caught.code).toBe('onboarding_revision_conflict');
    expect(caught.problem.title).toBe('Conflict');
    expect(caught.problem.status).toBe(409);
  });

  it('falls back to ApiError when the error body is not problem+json', async () => {
    const { apiRequest, fetchMock } = loadClient();
    fetchMock.mockResolvedValue(textResponse(500, 'upstream exploded'));

    let caught: unknown;

    try {
      await apiRequest('/v1/me');
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(ApiError);
    expect(caught).not.toBeInstanceOf(ProblemError);

    if (!(caught instanceof ApiError)) throw new Error('Expected ApiError');

    expect(caught.status).toBe(500);
    expect(caught.message).toBe('upstream exploded');
  });

  it('issues a single refresh for concurrent 401 responses then retries originals', async () => {
    const { apiRequest, fetchMock, setToken } = loadClient('ios');
    setToken('stale');

    let refreshCalls = 0;

    const { promise: refreshGate, resolve: refreshRelease } =
      Promise.withResolvers<Response>();

    fetchMock.mockImplementation(async (input, init) => {
      const url = String(input);
      const method = (init?.method ?? 'GET').toUpperCase();
      const auth = new Headers(init?.headers).get('Authorization');

      if (url.endsWith('/v1/auth/refresh') && method === 'POST') {
        refreshCalls += 1;

        return refreshGate;
      }

      if (url.endsWith('/v1/dashboard') || url.endsWith('/v1/me')) {
        if (auth === 'Bearer stale') return emptyResponse(401);

        if (auth === 'Bearer fresh') {
          return jsonResponse(200, {
            ok: true,
            path: url.endsWith('/v1/me') ? 'me' : 'dashboard',
          });
        }

        return emptyResponse(401);
      }

      return emptyResponse(404);
    });

    const first = apiRequest<{ ok: boolean; path: string }>('/v1/dashboard');
    const second = apiRequest<{ ok: boolean; path: string }>('/v1/me');

    for (let i = 0; i < 50 && refreshCalls < 1; i += 1) {
      await Promise.resolve();
    }

    expect(refreshCalls).toBe(1);

    refreshRelease(
      jsonResponse(200, {
        session: {
          kind: 'bearer',
          token: 'fresh',
          expiresAt: '2099-01-01T00:00:00Z',
        },
      }),
    );

    await expect(Promise.all([first, second])).resolves.toEqual([
      { ok: true, path: 'dashboard' },
      { ok: true, path: 'me' },
    ]);

    expect(refreshCalls).toBe(1);
  });
});

describe('api client unreachable server', () => {
  it('turns a rejected fetch into NetworkError and keeps the transport cause', async () => {
    const refused = new TypeError(
      'fetch failed: Could not connect to the server.',
    );

    const { apiRequest } = loadClient('ios', async () => {
      throw refused;
    });

    const failure = apiRequest('/v1/me').catch((cause: unknown) => cause);

    await expect(failure).resolves.toBeInstanceOf(NetworkError);
    await expect(failure).resolves.toMatchObject({ cause: refused });
  });

  it('lets a caller abort through unchanged rather than reporting it offline', async () => {
    const controller = new AbortController();
    const aborted = new DOMException('Aborted', 'AbortError');

    const { apiRequest } = loadClient('ios', async () => {
      controller.abort();
      throw aborted;
    });

    await expect(
      apiRequest('/v1/me', { signal: controller.signal }),
    ).rejects.toBe(aborted);
  });

  it('hides server failures behind the caller copy but keeps 4xx problem detail', async () => {
    const fallback = 'Could not save your answers. Please try again.';

    const { apiRequest, fetchMock } = loadClient();

    fetchMock.mockResolvedValueOnce(
      textResponse(502, '<html>upstream connect error</html>'),
    );

    const broken = await apiRequest('/v1/me').catch((cause: unknown) => cause);

    fetchMock.mockResolvedValueOnce(
      jsonResponse(
        409,
        { status: 409, detail: 'Your answers changed on another device.' },
        { 'Content-Type': 'application/problem+json' },
      ),
    );

    const conflict = await apiRequest('/v1/me').catch(
      (cause: unknown) => cause,
    );

    expect(isUnexpectedFailure(broken)).toBe(true);
    expect(errorMessage(broken, fallback)).toBe(fallback);
    expect(isUnexpectedFailure(conflict)).toBe(false);
    expect(errorMessage(conflict, fallback)).toBe(
      'Your answers changed on another device.',
    );
  });
});
