import { LinearGradient } from 'expo-linear-gradient';
import {
  Platform,
  ScrollView,
  StyleSheet,
  View,
  type ScrollViewProps,
  type ViewProps,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { useWebThemeColor, webScrollProps } from './mobileWeb';

import { colors, layout } from '@/theme';

type Tone = 'tint' | 'welcome' | 'detail' | 'surface';

const web = Platform.OS === 'web';

type ScreenProps = ViewProps & {
  tone?: Tone;
  padded?: boolean;
  scroll?: boolean;
  scrollProps?: ScrollViewProps;
  footer?: React.ReactNode;
  edges?: ('top' | 'bottom')[];
};

const gradients: Record<
  'welcome' | 'detail',
  readonly [string, string, ...string[]]
> = {
  welcome: colors.welcomeGradient,
  detail: colors.detailGradient,
};

export function Screen({
  tone = 'tint',
  padded = true,
  scroll = false,
  scrollProps,
  footer,
  edges = ['top', 'bottom'],
  style,
  children,
  ...props
}: ScreenProps) {
  const insets = useSafeAreaInsets();

  const top = edges.includes('top');
  const bottom = edges.includes('bottom');

  const gradient =
    tone === 'welcome' || tone === 'detail' ? gradients[tone] : null;

  const backgroundColor =
    tone === 'surface' ? colors.surface : colors.screenTint;

  useWebThemeColor(gradient?.[0] ?? backgroundColor);

  const content = (
    <View style={[styles.inner, padded && styles.padded, style]} {...props}>
      {children}
    </View>
  );

  const body = scroll ? (
    <ScrollView
      {...webScrollProps}
      contentContainerStyle={[styles.scrollContent, padded && styles.padded]}
      showsVerticalScrollIndicator={false}
      {...scrollProps}>
      {children}
    </ScrollView>
  ) : (
    content
  );

  const shell = (
    <View
      {...(web && {
        dataSet: {
          safeArea: 'screen',
          safeTop: top ? '' : undefined,
          safeBottom: bottom ? '' : undefined,
        },
      })}
      style={[
        styles.root,
        !web && {
          paddingTop: top ? insets.top : 0,
          paddingBottom: bottom ? insets.bottom : 0,
        },
        !gradient && { backgroundColor },
      ]}>
      <View style={styles.maxWidth}>
        {body}
        {footer}
      </View>
    </View>
  );

  if (gradient) {
    return (
      <LinearGradient colors={[...gradient]} style={styles.root}>
        {shell}
      </LinearGradient>
    );
  }

  return shell;
}

const styles = StyleSheet.create({
  root: {
    flex: 1,
    width: '100%',
    alignItems: 'center',
  },
  maxWidth: {
    flex: 1,
    width: '100%',
    maxWidth: layout.maxContentWidth,
  },
  inner: {
    flex: 1,
  },
  padded: {
    paddingHorizontal: layout.screenPadding,
  },
  scrollContent: {
    flexGrow: 1,
    paddingBottom: 24,
  },
});
