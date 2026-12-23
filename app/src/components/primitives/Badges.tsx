import { StyleSheet, View } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { formatCount } from '@/domain/format';
import { colors, riskColors, type RiskLevel } from '@/theme';

type Props = {
  level: RiskLevel;
  label?: string;
};

const labels: Record<RiskLevel, string> = {
  high: 'High',
  medium: 'Medium',
  low: 'Low',
};

export function RiskBadge({ level, label }: Props) {
  const palette = riskColors[level];

  return (
    <View style={[styles.badge, { backgroundColor: palette.bg }]}>
      <AppText variant="label" color={palette.text} weight="600">
        {label ?? labels[level]}
      </AppText>
    </View>
  );
}

export function TagPill({ label }: { label: string }) {
  return (
    <View style={styles.tag}>
      <AppText variant="label" color={colors.muted} weight="400">
        {label}
      </AppText>
    </View>
  );
}

export function CountBadge({ count }: { count?: number }) {
  return (
    <View style={styles.count}>
      <AppText
        variant="caption"
        color={colors.accentDeep}
        weight="600"
        style={styles.countText}>
        {count == null ? null : formatCount(count)}
      </AppText>
    </View>
  );
}

const styles = StyleSheet.create({
  badge: {
    minHeight: 22,
    flexShrink: 0,
    borderRadius: 11,
    paddingHorizontal: 10,
    alignItems: 'center',
    justifyContent: 'center',
  },
  tag: {
    maxWidth: '100%',
    borderRadius: 10,
    backgroundColor: colors.tagBg,
    paddingHorizontal: 8,
    paddingVertical: 3,
  },
  count: {
    minWidth: 54,
    minHeight: 24,
    flexShrink: 0,
    borderRadius: 12,
    backgroundColor: colors.accentSoft,
    paddingHorizontal: 8,
    paddingVertical: 4,
  },
  countText: { textAlign: 'center', fontVariant: ['tabular-nums'] },
});
