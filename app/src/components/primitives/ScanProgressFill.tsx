import { View, type ViewStyle } from 'react-native';

export type ScanProgressFillProps = {
  style: ViewStyle;
  offset: `${number}%`;
};

export function ScanProgressFill({ style, offset }: ScanProgressFillProps) {
  return <View style={[style, { transform: [{ translateX: offset }] }]} />;
}
