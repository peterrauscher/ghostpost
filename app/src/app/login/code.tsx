import { errorMessage, ProblemError } from '@/services/api/problem';
import { router } from 'expo-router';
import { useEffect, useRef, useState } from 'react';
import { Platform, StyleSheet, TextInput, View } from 'react-native';
import { AppText, BackButton, Button, Screen } from '@/components';
import { InlineError } from '@/components/primitives/InlineError';
import {
  useWebAuthViewport,
  webAuthScreenProps,
} from '@/components/primitives/mobileWeb';
import { useFailureToast } from '@/features/failure-toast';
import { useAuth } from '@/providers/auth-provider';
import { colors } from '@/theme';

const RESEND_COOLDOWN_SECS = 30;

const RETRYABLE_CODES = {
  AUTH_CODE_INVALID: true,
  AUTH_RATE_LIMITED: true,
} as const;

interface VerifyFailure {
  message: string;
  flowAlive: boolean;
}

/** Maps a verify failure to (message, flowAlive). Non-retryable problems send
 * the user back to the email step; everything else stays on this screen. */
function verifyFailure(cause: unknown): VerifyFailure {
  if (cause instanceof ProblemError) {
    if (cause.status === 403 || cause.status === 410) {
      return {
        message: 'Your sign-in request expired. Start again with your email.',
        flowAlive: false,
      };
    }

    if (
      (cause.code !== undefined &&
        Object.hasOwn(RETRYABLE_CODES, cause.code)) ||
      cause.status === 429
    ) {
      return { message: cause.message, flowAlive: true };
    }
  }

  return {
    message: errorMessage(
      cause,
      'Could not verify the code. Please try again.',
    ),
    flowAlive: true,
  };
}

export default function LoginCodeScreen() {
  const auth = useAuth();
  const [code, setCode] = useState('');
  const [verifying, setVerifying] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const reportFailure = useFailureToast();
  const [resendIn, setResendIn] = useState(RESEND_COOLDOWN_SECS);
  const [resending, setResending] = useState(false);
  const inputRef = useRef<TextInput>(null);

  useWebAuthViewport();

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  useEffect(() => {
    if (resendIn <= 0) return;
    const timer = setTimeout(() => setResendIn((secs) => secs - 1), 1000);

    return () => clearTimeout(timer);
  }, [resendIn]);

  const email = auth.pendingEmail;

  const verify = async () => {
    if (!/^\d{6}$/.test(code) || verifying) return;
    setVerifying(true);
    setError(null);

    try {
      await auth.verifyCode(code);
      router.replace('/');
    } catch (cause: unknown) {
      // Server trouble: keep the typed code so the user can retry it as-is.
      if (!reportFailure(cause)) {
        const failure = verifyFailure(cause);
        setError(failure.message);
        setCode('');

        if (!failure.flowAlive) router.replace('/login');
      }
    } finally {
      setVerifying(false);
    }
  };

  const resend = async () => {
    if (resendIn > 0 || !email || resending) return;
    setResending(true);
    setError(null);

    try {
      await auth.requestCode(email);
      setResendIn(RESEND_COOLDOWN_SECS);
      setCode('');
      setError(null);
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setError(
          errorMessage(cause, 'Could not resend the code. Please try again.'),
        );
    } finally {
      setResending(false);
    }
  };

  const maskedEmail = email
    ? email.replace(/^(.).*(@.*)$/, '$1•••••$2')
    : 'your email';

  return (
    <Screen tone="welcome" {...webAuthScreenProps}>
      <View style={styles.header}>
        <BackButton onPress={() => router.back()} />
      </View>
      <View style={styles.content}>
        <AppText accessibilityRole="header" variant="title" align="center">
          check your email
        </AppText>
        <AppText variant="bodyRegular" color={colors.muted} align="center">
          We sent a six-digit code to {maskedEmail}. It expires in ten minutes.
        </AppText>
        <View style={styles.field}>
          <AppText aria-hidden variant="caption" weight="600">
            Sign-in code
          </AppText>
          <TextInput
            accessibilityLabel="Sign-in code"
            {...(Platform.OS === 'web' && {
              autoCapitalize: 'none' as const,
              autoComplete: 'one-time-code' as const,
              autoCorrect: false,
              enterKeyHint: 'done' as const,
              onSubmitEditing: () => void verify(),
            })}
            keyboardType="number-pad"
            inputMode="numeric"
            maxLength={6}
            onChangeText={setCode}
            placeholder="••••••"
            placeholderTextColor={colors.muted}
            ref={inputRef}
            style={styles.input}
            value={code}
          />
        </View>
        <InlineError message={error} align="center" />
      </View>
      <View style={styles.footer}>
        <Button
          label="verify and continue"
          onPress={() => void verify()}
          disabled={!/^\d{6}$/.test(code)}
          loading={verifying}
        />
        <View>
          <Button
            label="resend code"
            accessibilityLabel={
              resendIn > 0
                ? `resend code in ${resendIn} seconds`
                : 'resend code'
            }
            onPress={() => void resend()}
            disabled={resendIn > 0 || !email || verifying}
            loading={resending}
            variant="secondary"
          />
          {resendIn > 0 ? (
            <View style={styles.countdownSlot} pointerEvents="none" aria-hidden>
              <AppText
                variant="caption"
                color={colors.inactiveInk}
                style={styles.countdown}>
                {String(resendIn).padStart(2, '0')}s
              </AppText>
            </View>
          ) : null}
        </View>
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  header: { paddingTop: 8 },
  countdownSlot: {
    position: 'absolute',
    top: 0,
    right: 16,
    bottom: 0,
    justifyContent: 'center',
  },
  countdown: {
    fontVariant: ['tabular-nums'],
  },
  content: { flex: 1, justifyContent: 'center', gap: 14 },
  field: { gap: 6 },
  input: {
    alignSelf: 'stretch',
    backgroundColor: colors.surface,
    borderColor: colors.controlBorder,
    borderRadius: 16,
    borderWidth: 1,
    color: colors.fg,
    fontSize: 24,
    fontVariant: ['tabular-nums'],
    letterSpacing: 8,
    paddingHorizontal: 16,
    paddingVertical: 14,
    textAlign: 'center',
  },
  footer: { gap: 10, paddingBottom: 12 },
});
