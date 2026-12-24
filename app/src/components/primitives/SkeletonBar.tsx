import { StyleSheet, View, type DimensionValue } from 'react-native';
import { colors, radii } from '@/theme';

export function SkeletonBar({
  width,
  height,
}: {
  width: DimensionValue;
  height: number;
}) {
  return <View aria-hidden style={[styles.bar, { width, height }]} />;
}

const styles = StyleSheet.create({
  bar: { borderRadius: radii.sm, backgroundColor: colors.border },
});
