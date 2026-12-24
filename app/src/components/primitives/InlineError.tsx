import { useWindowDimensions, View } from 'react-native';
import { AppText } from '@/components/primitives/AppText';
import { colors, typography } from '@/theme';

export function InlineError({
  message,
  align,
}: {
  message?: string | null;
  align?: 'center';
}) {
  const { fontScale } = useWindowDimensions();

  return (
    <View style={{ minHeight: 2 * typography.caption.lineHeight * fontScale }}>
      {message ? (
        <AppText
          accessibilityRole="alert"
          variant="caption"
          color={colors.riskHighText}
          align={align}>
          {message}
        </AppText>
      ) : null}
    </View>
  );
}
