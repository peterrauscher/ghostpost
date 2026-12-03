import { ApiError } from '@/services/api/problem';

/** Only an explicit 401 means the session is gone; transport and server
 * failures leave the current user and status untouched. */
export function shouldClearSession(cause: unknown): boolean {
  return cause instanceof ApiError && cause.status === 401;
}
