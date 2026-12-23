import { LinearGradient } from 'expo-linear-gradient';
import type { LucideIcon } from 'lucide-react-native';
import {
  Pressable,
  StyleSheet,
  View,
  type PressableProps,
  type StyleProp,
  type ViewStyle,
} from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { colors, layout, radii, shadows } from '@/theme';

type Variant = 'primary' | 'dark' | 'secondary' | 'danger' | 'disabled';

type Props = Omit<PressableProps, 'style'> & {
  label: string;
  variant?: Variant;
  loading?: boolean;
  icon?: LucideIcon;
  iconPosition?: 'left' | 'right';
  style?: StyleProp<ViewStyle>;
};

export function Button({
  label,
  variant = 'primary',
  loading = false,
  disabled,
  icon: Icon,
  iconPosition = 'right',
  accessibilityState,
  style,
  ...props
}: Props) {
  const isDisabled = disabled || variant === 'disabled' || loading;

  const inactive = isDisabled && !loading;
  const primary = variant === 'primary' || variant === 'disabled';

  const ink = inactive
    ? colors.inactiveInk
    : variant === 'secondary'
      ? colors.muted
      : variant === 'danger'
        ? colors.riskHighText
        : colors.white;

  const textVariant = primary ? 'body' : 'bodyLg';

  const labelNode = (
    <AppText
      variant={textVariant}
      color={ink}
      weight="600"
      style={styles.label}>
      {label}
    </AppText>
  );

  const iconNode = Icon ? (
    <Icon size={18} color={ink} strokeWidth={2.4} />
  ) : null;

  const content = (
    <>
      <View
        style={[styles.content, loading && styles.hiddenLabel]}
        aria-hidden={loading}>
        {iconPosition === 'left' ? iconNode : null}
        {labelNode}
        {iconPosition === 'right' ? iconNode : null}
      </View>
      {loading ? (
        <View style={styles.pending} pointerEvents="none" aria-hidden>
          <AppText variant={textVariant} color={ink} weight="600">
            Working…
          </AppText>
        </View>
      ) : null}
    </>
  );

  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      aria-busy={loading || undefined}
      accessibilityState={{
        ...accessibilityState,
        busy: loading,
        disabled: isDisabled,
      }}
      disabled={isDisabled}
      style={({ pressed }) => [
        styles.outline,
        !primary && styles.secondarySize,
        inactive && styles.inactive,
        !inactive && variant === 'dark' && styles.dark,
        !inactive && variant === 'secondary' && styles.secondary,
        !inactive && variant === 'danger' && styles.danger,
        pressed && !isDisabled && styles.pressed,
        style,
      ]}
      {...props}>
      {primary && !inactive ? (
        <LinearGradient
          colors={[...colors.buttonGradient]}
          start={{ x: 0, y: 0 }}
          end={{ x: 1, y: 1 }}
          style={[styles.base, !loading && shadows.button]}>
          {content}
        </LinearGradient>
      ) : (
        content
      )}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  base: {
    minHeight: 50,
    borderRadius: radii.full,
    alignItems: 'center',
    justifyContent: 'center',
    width: '100%',
  },
  outline: {
    minHeight: 50,
    width: '100%',
    borderRadius: radii.full,
    alignItems: 'center',
    justifyContent: 'center',
  },
  hiddenLabel: { opacity: 0 },
  pending: {
    ...StyleSheet.absoluteFill,
    alignItems: 'center',
    justifyContent: 'center',
  },
  content: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 8,
    paddingHorizontal: 16,
    paddingVertical: 8,
    maxWidth: '100%',
  },
  label: { flexShrink: 1, textAlign: 'center' },
  secondarySize: { minHeight: layout.darkButtonHeight },
  dark: { backgroundColor: colors.black, ...shadows.darkButton },
  secondary: {
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.controlBorder,
  },
  danger: {
    backgroundColor: colors.surface,
    borderWidth: 1,
    borderColor: colors.riskHighText,
  },
  inactive: { backgroundColor: colors.inactiveSurface },
  pressed: { opacity: 0.88 },
});
