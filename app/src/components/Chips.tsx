import { Pressable, StyleSheet, View, type ViewStyle } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { formatCount } from '@/domain/format';
import { colors, radii, riskColors, type RiskLevel } from '@/theme';

type FilterProps = {
  label: string;
  count?: number;
  active?: boolean;
  risk?: RiskLevel | 'all';
  onPress?: () => void;
  style?: ViewStyle;
};

export function FilterChip({
  label,
  count,
  active = false,
  risk = 'all',
  onPress,
  style,
}: FilterProps) {
  return (
    <Pressable
      accessibilityRole="button"
      aria-pressed={active}
      onPress={onPress}
      style={({ pressed }) => [
        styles.chip,
        active && styles.active,
        pressed && styles.pressed,
        style,
      ]}>
      {risk !== 'all' ? (
        <View
          style={[
            styles.dot,
            { backgroundColor: active ? colors.white : riskColors[risk].dot },
          ]}
        />
      ) : null}
      <AppText
        variant="caption"
        color={active ? colors.white : colors.muted}
        weight="500"
        style={styles.chipLabel}>
        {label}
      </AppText>
      <AppText
        variant="label"
        color={active ? colors.white : colors.muted}
        weight="500"
        style={styles.count}>
        {count == null ? null : formatCount(count)}
      </AppText>
    </Pressable>
  );
}

type FocusProps = {
  label: string;
  symbol: string;
};

export function FocusChip({ label, symbol }: FocusProps) {
  return (
    <View style={styles.focus}>
      <View style={styles.focusIcon}>
        <AppText style={{ fontSize: 10 }}>{symbol}</AppText>
      </View>
      <AppText
        variant="caption"
        color={colors.muted}
        weight="500"
        style={styles.focusLabel}>
        {label}
      </AppText>
    </View>
  );
}

const styles = StyleSheet.create({
  chip: {
    minHeight: 44,
    borderRadius: radii.xl,
    paddingHorizontal: 8,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
    borderColor: colors.controlBorder,
    backgroundColor: colors.surface,
    borderWidth: 1,
  },
  chipLabel: { flex: 1, fontSize: 13 },
  dot: { width: 6, height: 6, borderRadius: 3 },
  count: {
    width: 36,
    textAlign: 'right',
    fontVariant: ['tabular-nums'],
  },
  active: {
    backgroundColor: colors.accentDeep,
    borderColor: colors.accentDeep,
  },
  pressed: { opacity: 0.88 },
  focus: {
    minHeight: 34,
    maxWidth: '100%',
    paddingVertical: 5,
    borderRadius: radii.xl,
    paddingHorizontal: 11,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.border,
  },
  focusLabel: { flexShrink: 1, minWidth: 0 },
  focusIcon: {
    width: 18,
    height: 18,
    flexShrink: 0,
    borderRadius: 9,
    backgroundColor: colors.accentSoft,
    alignItems: 'center',
    justifyContent: 'center',
  },
});
