import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useCallback } from 'react';

import { buildNotifications } from '@/domain/notifications';
import { usePlatformCatalogQuery } from '@/features/hooks';
import { identityKeys } from '@/features/query-keys';
import { useAuth } from '@/providers/auth-provider';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { readSeen, writeSeen } from '@/services/notification-seen';

/** The notification feed with this device's read state. */
export function useNotifications() {
  const auth = useAuth();
  const lifecycle = useLifecycle();
  const catalog = usePlatformCatalogQuery();
  const client = useQueryClient();
  const userId = auth.user?.id ?? '';

  const seenKey = identityKeys.notificationsSeen(
    auth.sessionGeneration,
    userId,
  );

  const seen = useQuery({
    queryKey: seenKey,
    queryFn: () => readSeen(userId),
    enabled: auth.status === 'authenticated' && !!auth.user,
  });

  const items = buildNotifications({
    scan: lifecycle.scan,
    entitlement: lifecycle.entitlement,
    gate: lifecycle.gate,
    platforms: catalog.data?.platforms,
  });

  // Until the read state loads, nothing counts as unread: no badge flicker.
  const unread = seen.data
    ? items.filter((item) => !seen.data.includes(item.id))
    : [];

  const markSeen = useCallback(
    async (ids: string[]) => {
      const previous = client.getQueryData<string[]>(seenKey) ?? [];
      const next = [...new Set([...previous, ...ids])];

      if (next.length === previous.length) return;
      client.setQueryData(seenKey, next);
      await writeSeen(userId, next);
    },
    [client, seenKey, userId],
  );

  return { items, unread, markSeen };
}
