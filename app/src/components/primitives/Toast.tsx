import { CircleAlert, CircleCheck, type LucideIcon } from 'lucide-react-native';
import { useCallback, useEffect, useRef, useState } from 'react';
import {
  AccessibilityInfo,
  Animated,
  Easing,
  Platform,
  type GestureResponderEvent,
  Pressable,
  StyleSheet,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { AppText } from '@/components/primitives/AppText';
import { colors, layout, motion, radii, shadows } from '@/theme';
import { useMotionPreference } from '@/theme/useMotionPreference';

export type ToastTone = 'success' | 'error';

export type ToastContent = {
  tone: ToastTone;
  title: string;
  message?: string;
  /** Showing the same id again keeps the toast up instead of replacing it.
   * Defaults to tone + text, so identical toasts never stack. */
  id?: string;
};

const tones: Record<
  ToastTone,
  { icon: LucideIcon; ink: string; wash: string }
> = {
  success: {
    icon: CircleCheck,
    ink: colors.riskLowText,
    wash: colors.riskLowBg,
  },
  error: {
    icon: CircleAlert,
    ink: colors.riskHighText,
    wash: colors.riskHighBg,
  },
};

export function toastKey({ id, tone, title, message }: ToastContent) {
  return id ?? `${tone}:${title}:${message ?? ''}`;
}

type Props = {
  toast: ToastContent;
  /** Bumped on every show; restarts the timer and re-enters if leaving. */
  revision: number;
  onHidden: () => void;
};

const web = Platform.OS === 'web';
const useNativeDriver = !web;
const easing = Easing.bezier(...motion.toast.easing);

/** Upward drag (px) or fling velocity that dismisses the toast. */
const DISMISS_DISTANCE = 24;
const DISMISS_VELOCITY = 0.5;

export function Toast({ toast, revision, onHidden }: Props) {
  const insets = useSafeAreaInsets();
  const reduceMotion = useMotionPreference();
  const [presence] = useState(() => new Animated.Value(0));
  const [drag] = useState(() => new Animated.Value(0));
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const leaving = useRef(false);
  /** Vertical swipe: where it started, the last sample, and its velocity. */
  const swipe = useRef({ startX: 0, startY: 0, y: 0, at: 0, velocity: 0 });

  const hide = useCallback(() => {
    clearTimeout(timer.current);
    leaving.current = true;
    Animated.timing(presence, {
      toValue: 0,
      duration: motion.toast.exit,
      easing,
      useNativeDriver,
    }).start(({ finished }) => {
      if (finished) onHidden();
    });
  }, [presence, onHidden]);

  const schedule = useCallback(() => {
    clearTimeout(timer.current);
    timer.current = setTimeout(hide, motion.toast.visibleFor);
  }, [hide]);

  /** Hold the toast while a finger is on it. */
  const pause = useCallback(() => clearTimeout(timer.current), []);

  const resume = useCallback(() => {
    if (!leaving.current) schedule();
  }, [schedule]);

  const settle = useCallback(() => {
    Animated.spring(drag, {
      toValue: 0,
      speed: 20,
      bounciness: 0,
      useNativeDriver,
    }).start();
    schedule();
  }, [drag, schedule]);

  useEffect(() => {
    if (leaving.current) {
      leaving.current = false;
      drag.setValue(0);
    }

    Animated.timing(presence, {
      toValue: 1,
      duration: motion.toast.enter,
      easing,
      useNativeDriver,
    }).start();
    schedule();

    // Android reads the live region and the web reads role="alert"; iOS
    // needs an explicit announcement for an overlay it never focuses.
    if (Platform.OS === 'ios')
      AccessibilityInfo.announceForAccessibility(
        [toast.title, toast.message].filter(Boolean).join('. '),
      );

    return () => clearTimeout(timer.current);
  }, [revision, presence, drag, schedule, toast.title, toast.message]);

  const touchStart = useCallback(({ nativeEvent }: GestureResponderEvent) => {
    swipe.current = {
      startX: nativeEvent.pageX,
      startY: nativeEvent.pageY,
      y: nativeEvent.pageY,
      at: Date.now(),
      velocity: 0,
    };

    return false;
  }, []);

  // Claim vertical drags from the Pressable; taps and sideways moves pass.
  const claimSwipe = useCallback(({ nativeEvent }: GestureResponderEvent) => {
    const dx = nativeEvent.pageX - swipe.current.startX;
    const dy = nativeEvent.pageY - swipe.current.startY;

    return Math.abs(dy) > 4 && Math.abs(dy) > Math.abs(dx);
  }, []);

  const swipeMove = useCallback(
    ({ nativeEvent }: GestureResponderEvent) => {
      const sample = swipe.current;
      const now = Date.now();

      if (now > sample.at)
        sample.velocity = (nativeEvent.pageY - sample.y) / (now - sample.at);
      sample.y = nativeEvent.pageY;
      sample.at = now;

      // Free upward, resisted downward: the toast leaves through the top.
      const dy = sample.y - sample.startY;
      drag.setValue(dy < 0 ? dy : dy / 4);
    },
    [drag],
  );

  const swipeEnd = useCallback(() => {
    const { y, startY, velocity } = swipe.current;

    if (y - startY < -DISMISS_DISTANCE || velocity < -DISMISS_VELOCITY) hide();
    else settle();
  }, [hide, settle]);

  const enterOffset = presence.interpolate({
    inputRange: [0, 1],
    outputRange: [reduceMotion ? 0 : -motion.toast.travel, 0],
  });

  const { icon: Icon, ink, wash } = tones[toast.tone];
  const spoken = [toast.title, toast.message].filter(Boolean).join('. ');

  return (
    <View
      {...(web && { dataSet: { safeTop: '' } })}
      style={[styles.viewport, !web && { paddingTop: insets.top }]}>
      <Animated.View
        onStartShouldSetResponderCapture={touchStart}
        onMoveShouldSetResponderCapture={claimSwipe}
        onResponderGrant={pause}
        onResponderMove={swipeMove}
        onResponderRelease={swipeEnd}
        onResponderTerminate={settle}
        style={[
          styles.toast,
          {
            opacity: presence,
            transform: [{ translateY: Animated.add(enterOffset, drag) }],
          },
        ]}>
        <Pressable
          accessibilityRole="alert"
          accessibilityLiveRegion="polite"
          accessibilityLabel={spoken}
          accessibilityHint="Dismisses this message"
          onPress={hide}
          onPressIn={pause}
          onPressOut={resume}
          style={styles.body}>
          <View style={[styles.icon, { backgroundColor: wash }]}>
            <Icon size={18} color={ink} strokeWidth={2.25} />
          </View>
          <View style={styles.copy}>
            <AppText variant="body" color={colors.fg}>
              {toast.title}
            </AppText>
            {toast.message ? (
              <AppText variant="bodyRegular" color={colors.muted}>
                {toast.message}
              </AppText>
            ) : null}
          </View>
        </Pressable>
      </Animated.View>
    </View>
  );
}

const styles = StyleSheet.create({
  viewport: {
    position: 'absolute',
    top: 0,
    left: 0,
    right: 0,
    alignItems: 'center',
    paddingHorizontal: layout.screenPadding,
    pointerEvents: 'box-none',
    zIndex: 10,
  },
  toast: {
    marginTop: 8,
    width: '100%',
    maxWidth: layout.maxContentWidth - 2 * layout.screenPadding,
    backgroundColor: colors.surface,
    borderColor: colors.border,
    borderRadius: radii['2xl'],
    borderWidth: 1,
    ...shadows.toast,
  },
  body: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
    minHeight: 60,
    paddingVertical: 12,
    paddingLeft: 12,
    paddingRight: 16,
  },
  icon: {
    width: 36,
    height: 36,
    borderRadius: 18,
    alignItems: 'center',
    justifyContent: 'center',
    flexShrink: 0,
  },
  copy: { flex: 1, minWidth: 0, gap: 2 },
});
