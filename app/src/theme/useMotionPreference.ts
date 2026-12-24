import { useEffect, useState } from 'react';
import { AccessibilityInfo } from 'react-native';

export function useMotionPreference() {
  const [reduceMotion, setReduceMotion] = useState(false);

  useEffect(() => {
    let canInitialize = true;

    const subscription = AccessibilityInfo.addEventListener(
      'reduceMotionChanged',
      (preference) => {
        canInitialize = false;
        setReduceMotion(preference);
      },
    );

    void AccessibilityInfo.isReduceMotionEnabled().then((preference) => {
      if (canInitialize) setReduceMotion(preference);
    });

    return () => {
      canInitialize = false;
      subscription.remove();
    };
  }, []);

  return reduceMotion;
}
