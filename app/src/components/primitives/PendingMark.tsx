import { Ellipsis } from 'lucide-react-native';
import { colors } from '@/theme';

export function PendingMark() {
  return <Ellipsis size={20} color={colors.accent} aria-hidden />;
}
