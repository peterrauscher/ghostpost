import { z } from 'zod';
import { ApiError, NetworkError, errorFromResponse } from './problem';

const CsrfResponseSchema = z.object({
  token: z.string().optional(),
  csrfToken: z.string().optional(),
});

const RefreshResponseSchema = z.object({
  session: z.object({ token: z.string().optional() }).optional(),
});

export interface ApiRequestOptions extends RequestInit {
  idempotencyKey?: string;
  skipAuthRefresh?: boolean;
}

export interface ApiClientDeps {
  baseUrl: string;
  platform: string;
  getBearerToken(): Promise<string | null>;
  setBearerToken(token: string | null): Promise<void>;
  fetch(input: RequestInfo | URL, init?: RequestInit): Promise<Response>;
}

export function createApiClient(deps: ApiClientDeps) {
  const isWeb = deps.platform === 'web';
  let csrfToken: string | null = null;
  let refreshFlight: Promise<boolean> | null = null;

  /** Every request goes through here: a rejected fetch means the request
   * never got an HTTP answer. Caller aborts stay AbortErrors. */
  async function send(
    input: RequestInfo | URL,
    init?: RequestInit,
  ): Promise<Response> {
    try {
      return await deps.fetch(input, init);
    } catch (cause) {
      if (init?.signal?.aborted) throw cause;
      throw new NetworkError({ cause });
    }
  }

  async function fetchCsrf(): Promise<string> {
    const response = await send(`${deps.baseUrl}/v1/auth/csrf`, {
      credentials: 'include',
    });

    if (!response.ok) throw await errorFromResponse(response);

    const body = CsrfResponseSchema.safeParse(await response.json());

    const token = body.success
      ? (body.data.token ?? body.data.csrfToken)
      : undefined;

    if (!token) throw new ApiError(500, 'CSRF bootstrap returned no token');
    csrfToken = token;

    return token;
  }

  async function refreshSession(): Promise<boolean> {
    if (!refreshFlight) {
      refreshFlight = (async () => {
        const headers = new Headers();
        const token = await deps.getBearerToken();

        if (token) headers.set('Authorization', `Bearer ${token}`);

        if (isWeb)
          headers.set('X-CSRF-Token', csrfToken ?? (await fetchCsrf()));

        const response = await send(`${deps.baseUrl}/v1/auth/refresh`, {
          method: 'POST',
          headers,
          credentials: 'include',
        });

        if (!response.ok) return false;

        if (!isWeb && response.status !== 204) {
          const body = RefreshResponseSchema.safeParse(await response.json());

          const sessionToken = body.success
            ? body.data.session?.token
            : undefined;

          if (sessionToken) await deps.setBearerToken(sessionToken);
        }

        return true;
      })().finally(() => {
        refreshFlight = null;
      });
    }

    return refreshFlight;
  }

  async function apiRequest<T>(
    path: string,
    options: ApiRequestOptions = {},
  ): Promise<T> {
    const method = (options.method ?? 'GET').toUpperCase();

    // Pre-auth endpoints carry their own proof (auth-init cookie / body secret),
    // so they cannot bootstrap the session-bound CSRF token.
    const requiresCsrf =
      isWeb &&
      !['GET', 'HEAD', 'OPTIONS'].includes(method) &&
      !['/v1/auth/send-code', '/v1/auth/verify-code'].includes(path);

    const execute = async (csrfRetry: boolean): Promise<Response> => {
      const headers = new Headers(options.headers);

      if (options.body != null && !headers.has('Content-Type'))
        headers.set('Content-Type', 'application/json');
      const token = await deps.getBearerToken();

      if (token) headers.set('Authorization', `Bearer ${token}`);

      if (options.idempotencyKey)
        headers.set('Idempotency-Key', options.idempotencyKey);

      if (requiresCsrf)
        headers.set('X-CSRF-Token', csrfToken ?? (await fetchCsrf()));

      const response = await send(`${deps.baseUrl}${path}`, {
        ...options,
        method,
        headers,
        credentials: 'include',
      });

      if (response.status === 403 && requiresCsrf && !csrfRetry) {
        csrfToken = null;
        await fetchCsrf();

        return execute(true);
      }

      return response;
    };

    let response = await execute(false);

    if (
      response.status === 401 &&
      !options.skipAuthRefresh &&
      path !== '/v1/auth/refresh'
    ) {
      if (await refreshSession()) response = await execute(false);
    }

    if (!response.ok) throw await errorFromResponse(response);

    if (response.status === 204) {
      // SAFETY: endpoints answered by 204 are declared as Promise<void>.
      return undefined as T;
    }

    // SAFETY: callers parameterize T to the endpoint's documented response body.
    return (await response.json()) as T;
  }

  return { apiRequest };
}
