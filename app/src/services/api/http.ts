import { apiRequest } from './client';
import type {
  GhostpostApi,
  NativeExchangeResponse,
  PlatformCatalog,
  ArchiveImport,
  ArchiveImportList,
  CoverageResponse,
  Entitlement,
  ReviewListQuery,
  ReserveArchiveResponse,
  SendCodeResponse,
} from './types';
import type {
  DashboardData,
  FlaggedPost,
  ReviewListData,
  ScanStatus,
  UserProfile,
} from '@/domain/types';
import type { OnboardingState } from '@/domain/onboarding';

const query = (values: ReviewListQuery) => {
  const params = new URLSearchParams();

  for (const [key, value] of Object.entries(values))
    if (value !== undefined) params.set(key, String(value));
  const encoded = params.toString();

  return encoded ? `?${encoded}` : '';
};

export const httpApi: GhostpostApi = {
  sendCode: (client, email) =>
    apiRequest<SendCodeResponse>('/v1/auth/send-code', {
      method: 'POST',
      body: JSON.stringify({ client, email }),
      skipAuthRefresh: true,
    }),
  verifyCodeWeb: (state, email, code) =>
    apiRequest<void>('/v1/auth/verify-code', {
      method: 'POST',
      body: JSON.stringify({ client: 'web', state, email, code }),
      skipAuthRefresh: true,
    }),
  verifyCodeNative: (state, email, code, exchangeSecret) =>
    apiRequest<NativeExchangeResponse>('/v1/auth/verify-code', {
      method: 'POST',
      body: JSON.stringify({
        client: 'native',
        state,
        email,
        code,
        exchangeSecret,
      }),
      skipAuthRefresh: true,
    }),
  logout: () => apiRequest<void>('/v1/auth/logout', { method: 'POST' }),
  getProfile: async () =>
    (await apiRequest<{ user: UserProfile }>('/v1/me')).user,
  updateName: async (firstName, lastName) =>
    (
      await apiRequest<{ user: UserProfile }>('/v1/me', {
        method: 'PATCH',
        body: JSON.stringify({ firstName, lastName }),
      })
    ).user,
  getOnboarding: () => apiRequest<OnboardingState>('/v1/me/onboarding'),
  putOnboarding: (state, idempotencyKey) =>
    apiRequest<OnboardingState>('/v1/me/onboarding', {
      method: 'PUT',
      body: JSON.stringify(state),
      idempotencyKey,
    }),
  getPlatforms: () => apiRequest<PlatformCatalog>('/v1/platforms'),
  getEntitlement: () => apiRequest<Entitlement>('/v1/me/entitlement'),
  getCoverage: () => apiRequest<CoverageResponse>('/v1/coverage'),
  listArchiveImports: (cursor, signal) => {
    const params = new URLSearchParams({ scanRelevant: 'true' });

    if (cursor) params.set('cursor', cursor);

    return apiRequest<ArchiveImportList>(`/v1/archive-imports?${params}`, {
      signal,
    });
  },
  reserveArchiveImport: (input, idempotencyKey) =>
    apiRequest<ReserveArchiveResponse>('/v1/archive-imports', {
      method: 'POST',
      body: JSON.stringify(input),
      idempotencyKey,
    }),
  completeArchiveImport: (id, idempotencyKey) =>
    apiRequest<ArchiveImport>(
      `/v1/archive-imports/${encodeURIComponent(id)}/complete`,
      { method: 'POST', idempotencyKey },
    ),
  createScan: (archiveImportIds, idempotencyKey) =>
    apiRequest<ScanStatus>('/v1/scans', {
      method: 'POST',
      body: JSON.stringify({ archiveImportIds }),
      idempotencyKey,
    }),
  getCurrentScan: () => apiRequest<ScanStatus>('/v1/scans/current'),
  getScan: (id) =>
    apiRequest<ScanStatus>(`/v1/scans/${encodeURIComponent(id)}`),
  getDashboard: (scanId) =>
    apiRequest<DashboardData>(`/v1/dashboard${query({ scanId })}`),
  getReviewList: (values: ReviewListQuery = {}, signal) =>
    apiRequest<ReviewListData>(`/v1/flags${query(values)}`, { signal }),
  getFlaggedPost: (id) =>
    apiRequest<FlaggedPost>(`/v1/flags/${encodeURIComponent(id)}`),
  applyReviewAction: (id, action, expectedStatus, idempotencyKey) =>
    apiRequest<FlaggedPost>(
      `/v1/flags/${encodeURIComponent(id)}/review-actions`,
      {
        method: 'POST',
        body: JSON.stringify({ action, expectedStatus }),
        idempotencyKey,
      },
    ),
  deleteAccount: (idempotencyKey) =>
    apiRequest<{ purgeDeadline?: string }>('/v1/me', {
      method: 'DELETE',
      idempotencyKey,
    }),
};
