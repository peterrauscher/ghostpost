import { router } from 'expo-router';
import { useState } from 'react';
import { Platform, StyleSheet, View } from 'react-native';
import { AppText, BackButton, Button, Screen } from '@/components';
import { useAuth } from '@/providers/auth-provider';
import { InlineError } from '@/components/primitives/InlineError';
import { TextField } from '@/components/primitives/TextField';
import {
  useWebAuthViewport,
  webAuthScreenProps,
} from '@/components/primitives/mobileWeb';
import { useFailureToast } from '@/features/failure-toast';
import { errorMessage } from '@/services/api/problem';
import { colors } from '@/theme';

export default function LoginScreen() {
  const auth = useAuth();
  const [email, setEmail] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reportFailure = useFailureToast();

  useWebAuthViewport();

  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim());

  const continueToCode = async () => {
    if (!emailValid || sending) return;
    setSending(true);
    setError(null);

    try {
      await auth.requestCode(email);
      router.push('/login/code');
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setError(
          errorMessage(
            cause,
            'Could not send a sign-in code. Please try again.',
          ),
        );
    } finally {
      setSending(false);
    }
  };

  return (
    <Screen tone="welcome" {...webAuthScreenProps}>
      <View style={styles.header}>
        <BackButton onPress={() => router.back()} />
      </View>
      <View style={styles.content}>
        <AppText accessibilityRole="header" variant="title" align="center">
          log in
        </AppText>
        <AppText variant="bodyRegular" color={colors.muted} align="center">
          We’ll email you a six-digit code to sign in or create an account.
        </AppText>
        <TextField
          label="Email address"
          autoCapitalize="none"
          autoComplete="email"
          autoCorrect={false}
          {...(Platform.OS === 'web' && {
            enterKeyHint: 'send' as const,
            onSubmitEditing: () => void continueToCode(),
          })}
          inputMode="email"
          keyboardType="email-address"
          onChangeText={setEmail}
          placeholder="you@example.com"
          value={email}
        />
        <InlineError message={error} align="center" />
      </View>
      <View style={styles.footer}>
        <Button
          label="send code"
          onPress={() => void continueToCode()}
          disabled={!emailValid}
          loading={sending}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  header: { paddingTop: 8 },
  content: { flex: 1, justifyContent: 'center', gap: 14 },
  footer: { paddingBottom: 12 },
});
