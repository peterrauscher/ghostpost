import { View, type ViewStyle } from 'react-native';
import type { ScanProgressFillProps } from './ScanProgressFill';
import { motion } from '@/theme';

const webFillProps = { dataSet: { scanProgressFill: '' } };

export function ScanProgressFill({ style, offset }: ScanProgressFillProps) {
  const webStyle: ViewStyle & {
    transitionDuration: string;
    transitionTimingFunction: string;
  } = {
    transform: [{ translateX: offset }],
    transitionDuration: `${motion.progress.duration}ms`,
    transitionTimingFunction: motion.progress.easing,
  };

  return <View {...webFillProps} style={[style, webStyle]} />;
}
