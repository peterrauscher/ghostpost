import { useQuery } from '@tanstack/react-query';
import { createContext, type ReactNode, useContext } from 'react';
import { deriveLifecycleGate, type LifecycleGate } from '@/domain/lifecycle';
import { usePlatformCatalogQuery } from '@/features/hooks';
import { identityKeys } from '@/features/query-keys';
import { useAuth } from '@/providers/auth-provider';
import { api } from '@/services/api';
import { ApiError } from '@/services/api/problem';
import {
  isArchiveProcessing,
  type ArchiveImport,
  type Entitlement,
} from '@/services/api/types';
import type { ScanStatus } from '@/domain/types';

interface LifecycleContextValue {
  gate: LifecycleGate;
  loading: boolean;
  imports: ArchiveImport[];
  archiveLoadFailed: boolean;
  /** The account's current plan; undefined until loaded. */
  entitlement?: Entitlement;
  entitlementLoadFailed: boolean;
  /** The latest scan; null when there has never been one. */
  scan?: ScanStatus | null;
  refetch(): Promise<void>;
}

const LifecycleContext = createContext<LifecycleContextValue | null>(null);

export function LifecycleProvider({ children }: { children: ReactNode }) {
  const auth = useAuth();
  const enabled = auth.status === 'authenticated' && !!auth.user;
  const g = auth.sessionGeneration;
  const u = auth.user?.id ?? 'anonymous';

  const catalog = usePlatformCatalogQuery();

  const onboarding = useQuery({
    queryKey: identityKeys.onboarding(g, u),
    queryFn: () => api.getOnboarding(),
    enabled,
  });

  const imports = useQuery({
    queryKey: identityKeys.imports(g, u),
    queryFn: async ({ signal }) => {
      const rows: ArchiveImport[] = [];
      let cursor: string | undefined;

      do {
        const page = await api.listArchiveImports(cursor, signal);

        for (const item of page.items) rows.push(item);
        cursor = page.nextCursor ?? undefined;
      } while (cursor);

      return rows;
    },
    enabled,
    refetchInterval: (query) =>
      query.state.data?.some((item) => isArchiveProcessing(item.status))
        ? 1500
        : false,
  });

  const scan = useQuery({
    queryKey: identityKeys.scanCurrent(g, u),
    queryFn: async () => {
      try {
        return await api.getCurrentScan();
      } catch (error) {
        if (error instanceof ApiError && error.status === 404) return null;
        throw error;
      }
    },
    enabled,
    refetchInterval: (query) =>
      query.state.data &&
      !['succeeded', 'failed', 'cancelled'].includes(query.state.data.status)
        ? 1200
        : false,
  });

  const entitlement = useQuery({
    queryKey: identityKeys.entitlement(g, u),
    queryFn: () => api.getEntitlement(),
    enabled,
  });

  const rows = imports.data ?? [];

  const gate = deriveLifecycleGate({
    authenticated: auth.status === 'authenticated',
    needsName: !!auth.user && !auth.user.firstName,
    onboarding: onboarding.data,
    platforms: catalog.data?.platforms,
    imports: rows,
    scan: scan.data,
    entitlement: entitlement.data,
  });

  const loading =
    auth.status === 'loading' ||
    (enabled &&
      [onboarding, imports, scan, entitlement].some(
        (query) => query.isPending,
      ));

  const value: LifecycleContextValue = {
    gate,
    loading,
    imports: rows,
    archiveLoadFailed: imports.isError && !imports.data,
    entitlement: entitlement.data,
    entitlementLoadFailed: entitlement.isError && !entitlement.data,
    scan: scan.data,
    refetch: async () => {
      await Promise.all([
        onboarding.refetch(),
        imports.refetch(),
        scan.refetch(),
        entitlement.refetch(),
      ]);
    },
  };

  return (
    <LifecycleContext.Provider value={value}>
      {children}
    </LifecycleContext.Provider>
  );
}

export function useLifecycle() {
  const value = useContext(LifecycleContext);

  if (!value)
    throw new Error('useLifecycle must be used inside LifecycleProvider');

  return value;
}
