import { ChevronRight } from 'lucide-react-native';
import { Pressable, StyleSheet, View } from 'react-native';

import { RiskBadge, TagPill } from '@/components/primitives/Badges';
import { AppText } from '@/components/primitives/AppText';
import { SurfaceCard } from '@/components/primitives/SurfaceCard';
import { SkeletonBar } from '@/components/primitives/SkeletonBar';
import { PlatformIcon } from '@/components/PlatformIcon';
import { colors, radii } from '@/theme';
import type { FlaggedPost } from '@/domain/types';
import { formatPostText } from '@/domain/format';

type CardProps = {
  post: FlaggedPost;
  onPress?: () => void;
};

export function FlaggedPostCard({ post, onPress }: CardProps) {
  return (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      disabled={!onPress}
      style={({ pressed }) => [styles.cardControl, pressed && styles.pressed]}>
      <SurfaceCard elevated={false} style={styles.card}>
        <View style={styles.header}>
          <PlatformIcon platform={post.platform} size={22} />
          <View style={styles.source}>
            <AppText variant="caption" color={colors.fg} weight="600">
              {post.platformLabel}
            </AppText>
            <AppText variant="label" color={colors.muted} weight="400">
              {post.date ?? 'date unavailable'}
            </AppText>
          </View>
          <RiskBadge level={post.risk} />
        </View>
        <AppText
          variant="body"
          color={colors.fg}
          weight="600"
          numberOfLines={3}>
          {formatPostText(post.quote)}
        </AppText>
        <View style={styles.footer}>
          <View style={styles.tags}>
            {[...new Set(post.tags)].map((tag) => (
              <TagPill key={tag} label={tag} />
            ))}
            {post.engagementLabel ? (
              <TagPill label={post.engagementLabel} />
            ) : null}
          </View>
          <ChevronRight
            size={16}
            color={colors.controlBorder}
            style={styles.chevron}
          />
        </View>
      </SurfaceCard>
    </Pressable>
  );
}

export function FlaggedPostSkeleton() {
  return (
    <SurfaceCard elevated={false} style={styles.card}>
      <View style={styles.header}>
        <SkeletonBar width={22} height={22} />
        <View style={styles.source}>
          <SkeletonBar width={86} height={16} />
        </View>
        <SkeletonBar width={56} height={22} />
      </View>
      <SkeletonBar width="94%" height={42} />
      <View style={styles.footer}>
        <SkeletonBar width={72} height={20} />
        <SkeletonBar width={56} height={20} />
      </View>
    </SurfaceCard>
  );
}

export function FlagListRow({ post, onPress }: CardProps) {
  return (
    <Pressable
      accessibilityRole="button"
      onPress={onPress}
      style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
      <PlatformIcon platform={post.platform} size={22} />
      <View style={styles.meta}>
        <AppText
          variant="caption"
          color={colors.fg}
          weight="600"
          numberOfLines={1}>
          {formatPostText(post.quote)}
        </AppText>
        <AppText variant="label" color={colors.muted} weight="400">
          {post.risk.charAt(0).toUpperCase() + post.risk.slice(1)} ·{' '}
          {post.category}
        </AppText>
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  cardControl: { borderRadius: radii['2xl'] },
  pressed: { opacity: 0.88 },
  card: {
    gap: 10,
  },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  source: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    alignItems: 'center',
    columnGap: 8,
    minWidth: 0,
    flex: 1,
  },
  footer: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
  },
  chevron: { flexShrink: 0 },
  tags: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    flex: 1,
    minWidth: 0,
    alignItems: 'center',
    gap: 4,
  },
  row: {
    minHeight: 48,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    paddingVertical: 4,
    borderTopWidth: 1,
    borderTopColor: colors.border,
  },
  meta: {
    flex: 1,
    minWidth: 0,
    gap: 1,
  },
});
