import type {
  ConcernOption,
  DashboardData,
  FlaggedPost,
  OnboardingAnswers,
  PlatformId,
  ReviewAction,
  ReviewListData,
  ScanStatus,
  UserProfile,
} from '@/domain/types';
import type { OnboardingState } from '@/domain/onboarding';

export type ClientKind = 'web' | 'native';

export interface SendCodeResponse {
  state: string;
  expiresAt: string;
  exchangeSecret?: string;
}

export interface NativeSession {
  kind: 'bearer';
  token: string;
  expiresAt: string;
}

export interface NativeExchangeResponse {
  user: UserProfile;
  session: NativeSession;
}

export interface PlatformCatalogItem {
  id: PlatformId;
  label: string;
  archiveEnabled: boolean;
  status?: string;
  glyph?: string;
  color?: string;
}

export interface PlatformCatalog {
  revision: string;
  platforms: PlatformCatalogItem[];
}

/** Presigned create-once PUT: send `headers` verbatim with the raw file as the body. */
export interface SignedPut {
  method: 'PUT';
  url: string;
  headers: Record<string, string>;
}

/** Mirrors the archive_imports.status CHECK in the backend migrations. */
export const ARCHIVE_IMPORT_STATUSES = [
  'awaiting_upload',
  'uploaded',
  'queued',
  'parsing',
  'normalizing',
  'ready',
  'failed',
  'rejected',
  'cancelled',
  'deleting',
  'deleted',
] as const;

export type ArchiveImportStatus = (typeof ARCHIVE_IMPORT_STATUSES)[number];

export function isArchiveProcessing(status: ArchiveImportStatus) {
  return (
    status === 'uploaded' ||
    status === 'queued' ||
    status === 'parsing' ||
    status === 'normalizing'
  );
}

export interface ArchiveImport {
  id: string;
  platform: PlatformId;
  status: ArchiveImportStatus;
  errorCode?: string | null;
  upload?: SignedPut;
  expiresAt?: string;
  createdAt?: string;
  coverageGaps?: string[] | null;
}

export interface CoveragePlatform {
  platform: PlatformId;
  itemCount: number;
  eligibleCount: number;
  undatedCount: number;
  earliest: string | null;
  latest: string | null;
  gaps: string[];
}

export interface CoverageResponse {
  platforms: CoveragePlatform[];
}

export interface ArchiveImportList {
  items: ArchiveImport[];
  nextCursor?: string | null;
}

export interface ReserveArchiveResponse {
  id: string;
  upload: SignedPut;
  expiresAt: string;
}

export interface Entitlement {
  status: string;
  productId: 'free_beta' | 'single' | 'sevenDay' | 'thirtyDay';
  validFrom: string;
  expiresAt: string | null;
  scanId: string | null;
  capabilities: {
    reviewAccess: boolean;
    rescansRemaining: number | null;
    platformLimit: number | null;
    postLimit: number | null;
  };
}

export interface ReviewListQuery {
  scanId?: string;
  risk?: 'all' | 'high' | 'medium' | 'low';
  status?: string;
  cursor?: string;
  limit?: number;
}

export interface GhostpostApi {
  sendCode(client: ClientKind, email: string): Promise<SendCodeResponse>;
  verifyCodeWeb(state: string, email: string, code: string): Promise<void>;
  verifyCodeNative(
    state: string,
    email: string,
    code: string,
    exchangeSecret: string,
  ): Promise<NativeExchangeResponse>;
  logout(): Promise<void>;
  getProfile(): Promise<UserProfile>;
  updateName(firstName: string, lastName: string): Promise<UserProfile>;
  getOnboarding(): Promise<OnboardingState>;
  putOnboarding(
    state: OnboardingState,
    idempotencyKey: string,
  ): Promise<OnboardingState>;
  getPlatforms(): Promise<PlatformCatalog>;
  getEntitlement(): Promise<Entitlement>;
  getCoverage(): Promise<CoverageResponse>;
  listArchiveImports(
    cursor?: string,
    signal?: AbortSignal,
  ): Promise<ArchiveImportList>;
  reserveArchiveImport(
    input: { platform: PlatformId; contentLength: number; contentType: string },
    idempotencyKey: string,
  ): Promise<ReserveArchiveResponse>;
  completeArchiveImport(
    id: string,
    idempotencyKey: string,
  ): Promise<ArchiveImport>;
  createScan(
    archiveImportIds: string[],
    idempotencyKey: string,
  ): Promise<ScanStatus>;
  getCurrentScan(): Promise<ScanStatus>;
  getScan(id: string): Promise<ScanStatus>;
  getDashboard(scanId?: string): Promise<DashboardData>;
  getReviewList(
    query?: ReviewListQuery,
    signal?: AbortSignal,
  ): Promise<ReviewListData>;
  getFlaggedPost(id: string): Promise<FlaggedPost>;
  applyReviewAction(
    id: string,
    action: ReviewAction,
    expectedStatus: string,
    idempotencyKey: string,
  ): Promise<FlaggedPost>;
  deleteAccount(idempotencyKey: string): Promise<{ purgeDeadline?: string }>;
}

export type { ConcernOption, OnboardingAnswers };
