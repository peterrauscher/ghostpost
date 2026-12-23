import { ChevronLeft } from 'lucide-react-native';
import { Pressable, StyleSheet, View } from 'react-native';

import { CountBadge } from '@/components/primitives/Badges';
import { AppText } from '@/components/primitives/AppText';
import { colors } from '@/theme';

type BackProps = {
  onPress?: () => void;
};

export function BackButton({ onPress }: BackProps) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel="Go back"
      onPress={onPress}
      style={({ pressed }) => [styles.back, pressed && styles.pressed]}>
      <ChevronLeft size={20} color={colors.fg} />
    </Pressable>
  );
}

type NavProps = {
  title: string;
  count?: number;
  onBack?: () => void;
  showCount?: boolean;
};

export function NavHeader({
  title,
  count,
  onBack,
  showCount = true,
}: NavProps) {
  return (
    <View style={styles.nav}>
      <BackButton onPress={onBack} />
      <AppText
        accessibilityRole="header"
        variant="bodyLg"
        color={colors.fg}
        weight="700"
        align="center"
        style={styles.title}>
        {title}
      </AppText>
      {showCount ? <CountBadge count={count} /> : <View style={styles.back} />}
    </View>
  );
}

export function CarouselDots({
  count,
  index,
  onSelect,
}: {
  count: number;
  index: number;
  onSelect: (index: number) => void;
}) {
  return (
    <View
      accessibilityLabel={`Page ${index + 1} of ${count}`}
      style={styles.dots}>
      {Array.from({ length: count }).map((_, i) => {
        const active = i === index;

        return (
          <Pressable
            key={i}
            accessibilityRole="button"
            accessibilityLabel={`Show page ${i + 1} of ${count}`}
            accessibilityState={{ selected: active }}
            aria-pressed={active}
            onPress={() => onSelect(i)}
            style={({ pressed }) => [
              styles.dotControl,
              pressed && styles.pressed,
            ]}>
            <View style={[styles.dotSlot, active && styles.dotActive]}>
              <View style={[styles.dotInactive, active && styles.dotHidden]} />
            </View>
          </Pressable>
        );
      })}
    </View>
  );
}

const styles = StyleSheet.create({
  back: {
    width: 44,
    height: 44,
    flexShrink: 0,
    borderRadius: 10,
    alignItems: 'center',
    justifyContent: 'center',
  },
  pressed: { opacity: 0.88 },
  nav: {
    minHeight: 50,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingHorizontal: 4,
  },
  title: {
    flex: 1,
    minWidth: 0,
  },
  dots: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
  },
  dotControl: {
    width: 44,
    height: 44,
    borderRadius: 10,
    alignItems: 'center',
    justifyContent: 'center',
  },
  dotSlot: {
    width: 20,
    height: 7,
    borderRadius: 999,
    alignItems: 'center',
  },
  dotActive: { backgroundColor: colors.accent },
  dotInactive: {
    width: 7,
    height: 7,
    borderRadius: 999,
    backgroundColor: colors.controlBorder,
  },
  dotHidden: { opacity: 0 },
});
