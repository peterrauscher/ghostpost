import { StyleSheet, TextInput, View, type TextInputProps } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { colors } from '@/theme';

/** A labelled text input; the visible label is also its accessible name. */
export function TextField({
  label,
  style,
  ...props
}: TextInputProps & { label: string }) {
  return (
    <View style={styles.field}>
      <AppText aria-hidden variant="caption" weight="600">
        {label}
      </AppText>
      <TextInput
        accessibilityLabel={label}
        placeholderTextColor={colors.muted}
        style={[styles.input, style]}
        {...props}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  field: { gap: 6 },
  input: {
    alignSelf: 'stretch',
    backgroundColor: colors.surface,
    borderColor: colors.controlBorder,
    borderRadius: 16,
    borderWidth: 1,
    color: colors.fg,
    paddingHorizontal: 16,
    paddingVertical: 14,
    // 16 px keeps iOS Safari from zooming into the field.
    fontSize: 16,
  },
});
