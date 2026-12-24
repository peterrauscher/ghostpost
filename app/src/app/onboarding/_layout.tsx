import { Stack } from 'expo-router';
import { Platform } from 'react-native';
import { motion } from '@/theme';
import { useMotionPreference } from '@/theme/useMotionPreference';

export default function OnboardingLayout() {
  const reduceMotion = useMotionPreference();

  return (
    <Stack
      screenOptions={{
        headerShown: false,
        animation:
          Platform.OS === 'ios' && !reduceMotion ? 'simple_push' : 'none',
        animationDuration: motion.navigation.duration,
        gestureEnabled: !reduceMotion,
      }}
    />
  );
}
