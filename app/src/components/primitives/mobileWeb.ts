import { useFocusEffect } from 'expo-router';
import { useCallback } from 'react';
import { Platform } from 'react-native';

import { layout } from '@/theme';

export const webScrollProps = Platform.select({
  web: { dataSet: { appScroll: 'contained' } },
});

export const webAuthScreenProps = Platform.select({
  web: {
    scroll: true,
    scrollProps: {
      contentContainerStyle: {
        flexGrow: 1,
        paddingHorizontal: layout.screenPadding,
      },
      keyboardShouldPersistTaps: 'handled' as const,
    },
  },
});

export function useWebThemeColor(color: string) {
  useFocusEffect(
    useCallback(() => {
      if (Platform.OS === 'web') {
        document
          .querySelector('meta[name="theme-color"]')
          ?.setAttribute('content', color);
      }
    }, [color]),
  );
}

export function useWebAuthViewport() {
  useFocusEffect(
    useCallback(() => {
      if (Platform.OS !== 'web' || !window.visualViewport) return;

      const viewport = window.visualViewport;
      const root = document.documentElement;

      // Safari can shrink only the visual viewport when the keyboard opens.
      // Keep the CTA under the finger through blur; restore on viewport resize.
      const reset = () => root.style.removeProperty('--auth-viewport-height');

      const sync = () => {
        const height = Math.round(viewport.height);

        if (viewport.scale !== 1 || height >= window.innerHeight) reset();
        else if (document.activeElement instanceof HTMLInputElement)
          root.style.setProperty('--auth-viewport-height', `${height}px`);
      };

      // Blurring before Safari dispatches the click can move the button out
      // from under the tap. Keep the field focused until the action runs.
      const keepFieldFocus = (event: PointerEvent) => {
        if (
          root.style.getPropertyValue('--auth-viewport-height') &&
          document.activeElement instanceof HTMLInputElement &&
          event.target instanceof Element &&
          event.target.closest('button')
        )
          event.preventDefault();
      };

      viewport.addEventListener('resize', sync);
      document.addEventListener('focusin', sync);
      document.addEventListener('pointerdown', keepFieldFocus);
      sync();

      return () => {
        viewport.removeEventListener('resize', sync);
        document.removeEventListener('focusin', sync);
        document.removeEventListener('pointerdown', keepFieldFocus);
        reset();
      };
    }, []),
  );
}
