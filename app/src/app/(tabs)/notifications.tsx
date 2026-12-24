import { useFocusEffect, useRouter } from 'expo-router';
import {
  CircleCheck,
  Gauge,
  Sparkles,
  TriangleAlert,
  type LucideIcon,
} from 'lucide-react-native';
import { useCallback } from 'react';
import { Platform, StyleSheet, View } from 'react-native';

import { AppText, Screen } from '@/components';
import { GhostAvatar } from '@/components/HomeHeader';
import { ListGroup, ListRow } from '@/components/ListRow';
import { formatDay } from '@/domain/format';
import type { NotificationKind } from '@/domain/notifications';
import { useNotifications } from '@/features/notifications';
import { colors } from '@/theme';

const look: Record<
  NotificationKind,
  { icon: LucideIcon; tone: 'default' | 'accent' | 'success' }
> = {
  scan: { icon: CircleCheck, tone: 'success' },
  'scan-stopped': { icon: TriangleAlert, tone: 'default' },
  usage: { icon: Gauge, tone: 'accent' },
  news: { icon: Sparkles, tone: 'accent' },
};

export default function NotificationsScreen() {
  const router = useRouter();
  const { items, unread, markSeen } = useNotifications();

  // Dots stay while the feed is open; leaving it marks what was shown as read.
  const shown = items.map((item) => item.id).join('\n');

  useFocusEffect(
    useCallback(
      () => () => void markSeen(shown ? shown.split('\n') : []),
      [markSeen, shown],
    ),
  );

  return (
    <Screen
      tone="tint"
      scroll
      edges={Platform.OS === 'web' ? ['top'] : undefined}>
      <View style={styles.content}>
        <AppText accessibilityRole="header" variant="title">
          updates
        </AppText>
        {items.length === 0 ? (
          <View style={styles.empty}>
            <GhostAvatar size={96} />
            <AppText variant="headline" align="center">
              You’re all caught up
            </AppText>
            <AppText color={colors.muted} align="center">
              Scan results, plan reminders and Ghostpost news will show up here.
            </AppText>
          </View>
        ) : (
          <ListGroup>
            {items.map((item) => {
              const { icon, tone } = look[item.kind];
              const href = item.href;

              return (
                <ListRow
                  key={item.id}
                  icon={icon}
                  tone={tone}
                  title={item.title}
                  subtitle={item.body}
                  detail={item.at ? formatDay(new Date(item.at)) : undefined}
                  unread={unread.some(({ id }) => id === item.id)}
                  onPress={href ? () => router.navigate(href) : undefined}
                />
              );
            })}
          </ListGroup>
        )}
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  content: { gap: 16, paddingTop: 8, paddingBottom: 24 },
  empty: {
    alignItems: 'center',
    gap: 10,
    paddingTop: 48,
    paddingHorizontal: 16,
  },
});
