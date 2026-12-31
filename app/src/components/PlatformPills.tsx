import { Check, Plus } from 'lucide-react-native';
import type { ReactNode } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import { PlatformIcon } from '@/components/PlatformIcon';
import { AppText } from '@/components/primitives/AppText';
import { SkeletonBar } from '@/components/primitives/SkeletonBar';
import { PLATFORM_OPTIONS, type PlatformId } from '@/domain/types';
import type { PlatformCatalogItem } from '@/services/api/types';
import { colors, radii, shadows } from '@/theme';

const LOGO = 30;
const CONTROL = 34;

type PillProps = {
  platform: PlatformId;
  /** Accessible name; the pill itself shows only the logo. */
  label: string;
  selected: boolean;
  /** Shown but not selectable yet. */
  comingSoon?: boolean;
  /** Temporarily not tappable (a save is in flight); looks unchanged. */
  disabled?: boolean;
  onPress?: () => void;
};

/** Tall capsule toggle: the platform logo above a plus / check control. */
export function PlatformPill({
  platform,
  label,
  selected,
  comingSoon,
  disabled,
  onPress,
}: PillProps) {
  return (
    <Pressable
      accessibilityRole="checkbox"
      accessibilityLabel={label}
      accessibilityHint={comingSoon ? 'Coming soon' : undefined}
      aria-checked={selected}
      aria-disabled={comingSoon || disabled}
      disabled={comingSoon || disabled}
      onPress={onPress}
      style={({ pressed }) => [
        styles.pill,
        selected && styles.pillOn,
        comingSoon && styles.pillSoon,
        pressed && styles.pressed,
      ]}>
      <View style={comingSoon && styles.logoSoon}>
        <PlatformIcon platform={platform} size={LOGO} />
      </View>
      <View
        style={[
          styles.control,
          selected ? styles.controlOn : styles.controlOff,
        ]}>
        {comingSoon ? (
          <AppText variant="micro" color={colors.muted}>
            soon
          </AppText>
        ) : selected ? (
          <Check size={16} color={colors.white} strokeWidth={3} />
        ) : (
          <Plus size={16} color={colors.inactiveInk} strokeWidth={2.5} />
        )}
      </View>
    </Pressable>
  );
}

/** Same footprint as a pill, for while the platform catalog loads. */
export function PlatformPillSkeleton() {
  return (
    <View style={[styles.pill, styles.pillSoon]}>
      <SkeletonBar width={LOGO} height={LOGO} />
      <View style={[styles.control, styles.controlOff]} />
    </View>
  );
}

/** One centered row; pills share the width down to a 320 px screen. */
export function PlatformPillRow({ children }: { children: ReactNode }) {
  return <View style={styles.row}>{children}</View>;
}

/** Selectable platforms first, then the ones that are coming soon. */
export const PLATFORM_DISPLAY_ORDER: PlatformId[] = [
  'x',
  'reddit',
  'instagram',
  'tiktok',
  'facebook',
];

export const PLATFORM_DISPLAY_LABELS: Partial<Record<PlatformId, string>> = {
  x: 'X (Twitter)',
};

/** The saved platforms that the catalog still lets the user scan. */
export function selectablePlatforms(
  catalog: readonly PlatformCatalogItem[] | undefined,
  ids: readonly PlatformId[],
): PlatformId[] {
  return ids.filter(
    (id) => catalog?.some((p) => p.id === id && p.archiveEnabled) ?? false,
  );
}

type ConnectionPillsProps = {
  /** Undefined while the catalog loads: same-size placeholders hold the row. */
  catalog: readonly PlatformCatalogItem[] | undefined;
  selected: readonly PlatformId[];
  onToggle: (platform: PlatformId) => void;
  disabled?: boolean;
};

/** The full platform catalog as a row of pills. */
export function ConnectionPills({
  catalog,
  selected,
  onToggle,
  disabled,
}: ConnectionPillsProps) {
  const platforms = catalog
    ?.slice()
    .sort(
      (a, b) =>
        Number(b.archiveEnabled) - Number(a.archiveEnabled) ||
        PLATFORM_DISPLAY_ORDER.indexOf(a.id) -
          PLATFORM_DISPLAY_ORDER.indexOf(b.id),
    );

  return (
    <PlatformPillRow>
      {platforms
        ? platforms.map((platform) => (
            <PlatformPill
              key={platform.id}
              platform={platform.id}
              label={PLATFORM_DISPLAY_LABELS[platform.id] ?? platform.label}
              selected={selected.includes(platform.id)}
              comingSoon={!platform.archiveEnabled}
              disabled={disabled}
              onPress={() => onToggle(platform.id)}
            />
          ))
        : PLATFORM_OPTIONS.map(({ id }) => <PlatformPillSkeleton key={id} />)}
    </PlatformPillRow>
  );
}

const styles = StyleSheet.create({
  row: {
    alignSelf: 'stretch',
    flexDirection: 'row',
    justifyContent: 'center',
    gap: 10,
  },
  pill: {
    flex: 1,
    maxWidth: 64,
    height: 116,
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingTop: 18,
    paddingBottom: 10,
    borderRadius: radii.full,
    borderWidth: 1.5,
    borderColor: colors.border,
    backgroundColor: colors.surface,
    ...shadows.card,
  },
  pillOn: { borderColor: colors.accent, backgroundColor: colors.accentWash },
  pillSoon: {
    backgroundColor: colors.screenTint,
    shadowOpacity: 0,
    elevation: 0,
  },
  pressed: { opacity: 0.9 },
  logoSoon: { opacity: 0.45 },
  control: {
    width: CONTROL,
    height: CONTROL,
    borderRadius: CONTROL / 2,
    alignItems: 'center',
    justifyContent: 'center',
  },
  controlOn: { backgroundColor: colors.accent },
  controlOff: { backgroundColor: colors.tagBg },
});
