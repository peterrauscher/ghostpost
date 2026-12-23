import { ChevronRight, type LucideIcon } from 'lucide-react-native';
import { Children, Fragment, type ReactNode } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { SurfaceCard } from '@/components/primitives/SurfaceCard';
import { colors } from '@/theme';

type Tone = 'default' | 'accent' | 'success' | 'danger';

const tones: Record<Tone, { ink: string; well: string; title: string }> = {
  default: { ink: colors.inactiveInk, well: colors.tagBg, title: colors.fg },
  accent: { ink: colors.accentDeep, well: colors.accentSoft, title: colors.fg },
  success: {
    ink: colors.riskLowText,
    well: colors.riskLowBg,
    title: colors.fg,
  },
  danger: {
    ink: colors.riskHighText,
    well: colors.riskHighBg,
    title: colors.riskHighText,
  },
};

type RowProps = {
  icon: LucideIcon;
  title: string;
  subtitle?: string;
  /** A secondary line under the subtitle, such as a date. */
  detail?: string;
  /** Defined for rows that can be unread: reserves the dot's slot either way. */
  unread?: boolean;
  tone?: Tone;
  /** Without it the row is informational: no chevron, not pressable. */
  onPress?: () => void;
  /** Overrides the default "title, subtitle" spoken name. */
  accessibilityLabel?: string;
};

/** One line in a ListGroup: icon well, title and optional subtitle, chevron. */
export function ListRow({
  icon: Icon,
  title,
  subtitle,
  detail,
  unread,
  tone = 'default',
  onPress,
  accessibilityLabel,
}: RowProps) {
  const palette = tones[tone];

  const body = (
    <>
      <View style={[styles.well, { backgroundColor: palette.well }]}>
        <Icon size={18} color={palette.ink} strokeWidth={2} />
      </View>
      <View style={styles.copy}>
        <AppText variant="body" color={palette.title}>
          {title}
        </AppText>
        {subtitle ? (
          <AppText variant="caption" color={colors.muted}>
            {subtitle}
          </AppText>
        ) : null}
        {detail ? (
          <AppText variant="label" color={colors.muted}>
            {detail}
          </AppText>
        ) : null}
      </View>
      {unread === undefined ? null : (
        <View style={[styles.dot, unread && styles.dotOn]} />
      )}
      {onPress ? (
        <ChevronRight size={18} color={colors.muted} strokeWidth={2} />
      ) : unread === undefined ? null : (
        // Feed rows line their dots up whether or not they open something.
        <View style={styles.chevronSlot} />
      )}
    </>
  );

  if (!onPress)
    return (
      <View
        accessible
        accessibilityLabel={
          unread
            ? ['Unread', title, subtitle, detail].filter(Boolean).join(', ')
            : undefined
        }
        style={styles.row}>
        {body}
      </View>
    );

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={
        (unread ? 'Unread: ' : '') + (accessibilityLabel ?? title)
      }
      accessibilityHint={subtitle}
      onPress={onPress}
      style={({ pressed }) => [styles.row, pressed && styles.pressed]}>
      {body}
    </Pressable>
  );
}

/** Rows on one card with hairlines between them, under an optional heading. */
export function ListGroup({
  title,
  children,
}: {
  title?: string;
  children: ReactNode;
}) {
  const rows = Children.toArray(children);

  return (
    <View style={styles.group}>
      {title ? (
        <AppText
          accessibilityRole="header"
          variant="captionBold"
          color={colors.muted}
          style={styles.heading}>
          {title}
        </AppText>
      ) : null}
      <SurfaceCard elevated={false} style={styles.card}>
        {rows.map((row, index) => (
          <Fragment key={index}>
            {index > 0 ? <View style={styles.divider} /> : null}
            {row}
          </Fragment>
        ))}
      </SurfaceCard>
    </View>
  );
}

const styles = StyleSheet.create({
  group: { gap: 8 },
  heading: { paddingHorizontal: 4 },
  card: { padding: 0, overflow: 'hidden' },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
    minHeight: 60,
    paddingHorizontal: 14,
    paddingVertical: 10,
  },
  pressed: { backgroundColor: colors.screenTint },
  well: {
    width: 36,
    height: 36,
    borderRadius: 12,
    alignItems: 'center',
    justifyContent: 'center',
    flexShrink: 0,
  },
  copy: { flex: 1, minWidth: 0, gap: 2 },
  dot: { width: 8, height: 8, borderRadius: 4, flexShrink: 0 },
  dotOn: { backgroundColor: colors.accent },
  chevronSlot: { width: 18 },
  divider: {
    height: StyleSheet.hairlineWidth,
    backgroundColor: colors.border,
    marginLeft: 62,
  },
});
