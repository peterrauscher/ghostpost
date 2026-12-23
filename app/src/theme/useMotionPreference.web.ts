import { useSyncExternalStore } from 'react';

const preference =
  typeof window === 'undefined'
    ? undefined
    : window.matchMedia('(prefers-reduced-motion: reduce)');

function subscribe(onChange: () => void) {
  preference?.addEventListener('change', onChange);

  return () => preference?.removeEventListener('change', onChange);
}

function snapshot() {
  return preference?.matches ?? false;
}

export function useMotionPreference() {
  return useSyncExternalStore(subscribe, snapshot, () => false);
}
