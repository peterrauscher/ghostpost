import '@/services/sentry';
import { Stack } from 'expo-router';
import { StatusBar } from 'expo-status-bar';
import * as SplashScreen from 'expo-splash-screen';
import { useFonts } from 'expo-font';
import { useEffect, useState } from 'react';
import { StyleSheet, View } from 'react-native';
import { AppText, Button, Screen } from '@/components';
import { AuthProvider, useAuth } from '@/providers/auth-provider';
import {
  LifecycleProvider,
  useLifecycle,
} from '@/providers/lifecycle-provider';
import { QueryProvider } from '@/providers/query-provider';
import { ToastProvider } from '@/providers/toast-provider';
import { useMotionPreference } from '@/theme/useMotionPreference';
import { colors } from '@/theme';
import '@/global.css';

SplashScreen.preventAutoHideAsync();

function StartupError() {
  const { refreshProfile } = useAuth();
  const [retrying, setRetrying] = useState(false);

  const retry = async () => {
    setRetrying(true);

    try {
      await refreshProfile();
    } finally {
      setRetrying(false);
    }
  };

  return (
    <Screen style={styles.startupError}>
      <View style={styles.startupCopy}>
        <AppText variant="title" color={colors.fg}>
          Something went wrong
        </AppText>
        <AppText color={colors.muted}>Please try again later.</AppText>
      </View>
      <Button label="Try again" loading={retrying} onPress={retry} />
    </Screen>
  );
}

function RootNavigator() {
  const { gate, loading } = useLifecycle();
  const auth = useAuth();
  const reduceMotion = useMotionPreference();

  const [fontsLoaded, fontError] = useFonts({
    'SN Pro': require('@/assets/fonts/SNPro-VariableFont_wght.ttf'),
  });

  const fontsSettled = fontsLoaded || !!fontError;
  const startupFailed = auth.status === 'loading' && !!auth.error;
  const ready = fontsSettled && (!loading || startupFailed);

  useEffect(() => {
    if (ready) void SplashScreen.hideAsync();
  }, [ready]);

  if (!ready) return null;

  if (startupFailed) return <StartupError />;

  return (
    <>
      <StatusBar style="dark" />
      <Stack
        screenOptions={{
          headerShown: false,
          animation: 'none',
          gestureEnabled: !reduceMotion,
        }}>
        <Stack.Screen name="index" />
        <Stack.Protected guard={gate === 'welcome'}>
          <Stack.Screen name="welcome" />
          <Stack.Screen name="login" />
        </Stack.Protected>
        {/* First visit after sign-up, and editing from Settings later. */}
        <Stack.Protected guard={gate !== 'welcome'}>
          <Stack.Screen name="name" />
        </Stack.Protected>
        <Stack.Protected guard={gate === 'onboarding'}>
          <Stack.Screen name="onboarding" />
        </Stack.Protected>
        <Stack.Protected guard={gate === 'awaiting_import' || gate === 'app'}>
          <Stack.Screen name="(tabs)" />
          <Stack.Screen name="settings" />
        </Stack.Protected>
        <Stack.Protected guard={gate === 'scanning'}>
          <Stack.Screen name="scan" />
        </Stack.Protected>
        <Stack.Protected guard={gate === 'app'}>
          <Stack.Screen name="review/index" />
          <Stack.Screen name="review/[id]" />
        </Stack.Protected>
      </Stack>
    </>
  );
}

export default function RootLayout() {
  return (
    <QueryProvider>
      <AuthProvider>
        <LifecycleProvider>
          <ToastProvider>
            <RootNavigator />
          </ToastProvider>
        </LifecycleProvider>
      </AuthProvider>
    </QueryProvider>
  );
}

const styles = StyleSheet.create({
  startupError: { justifyContent: 'center', gap: 24 },
  startupCopy: { gap: 8 },
});
