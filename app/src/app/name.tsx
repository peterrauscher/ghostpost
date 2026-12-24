import { router } from 'expo-router';
import { useState } from 'react';
import { Platform, StyleSheet, View } from 'react-native';

import { AppText, BackButton, Button, Screen } from '@/components';
import { InlineError } from '@/components/primitives/InlineError';
import {
  useWebAuthViewport,
  webAuthScreenProps,
} from '@/components/primitives/mobileWeb';
import { TextField } from '@/components/primitives/TextField';
import { useFailureToast } from '@/features/failure-toast';
import { useAuth } from '@/providers/auth-provider';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { errorMessage } from '@/services/api/problem';
import { colors } from '@/theme';

/** Asked once after sign-up; also where Settings sends people to change it. */
export default function NameScreen() {
  const auth = useAuth();
  const { gate } = useLifecycle();
  const reportFailure = useFailureToast();
  // Decided on arrival: saving the name moves the gate on.
  const [editing] = useState(gate !== 'name');
  const [first, setFirst] = useState(auth.user?.firstName ?? '');
  const [last, setLast] = useState(auth.user?.lastName ?? '');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useWebAuthViewport();

  const complete = first.trim().length > 0 && last.trim().length > 0;

  const save = async () => {
    if (!complete || saving) return;
    setSaving(true);
    setError(null);

    try {
      await auth.updateName(first, last);

      if (editing) router.back();
      else router.replace('/');
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setError(
          errorMessage(cause, 'Could not save your name. Please try again.'),
        );
    } finally {
      setSaving(false);
    }
  };

  const submitOnWeb = Platform.OS === 'web' && {
    onSubmitEditing: () => void save(),
  };

  return (
    <Screen tone="welcome" {...webAuthScreenProps}>
      <View style={styles.header}>
        {editing ? <BackButton onPress={() => router.back()} /> : null}
      </View>
      <View style={styles.content}>
        <AppText accessibilityRole="header" variant="title" align="center">
          {editing ? 'your name' : 'what’s your name?'}
        </AppText>
        <AppText variant="bodyRegular" color={colors.muted} align="center">
          This is how Ghostpost greets you.
        </AppText>
        <TextField
          label="First name"
          autoCapitalize="words"
          autoComplete="given-name"
          textContentType="givenName"
          autoCorrect={false}
          maxLength={100}
          onChangeText={setFirst}
          value={first}
          {...(Platform.OS === 'web' && { enterKeyHint: 'next' as const })}
        />
        <TextField
          label="Last name"
          autoCapitalize="words"
          autoComplete="family-name"
          textContentType="familyName"
          autoCorrect={false}
          maxLength={100}
          onChangeText={setLast}
          value={last}
          {...(Platform.OS === 'web' && { enterKeyHint: 'done' as const })}
          {...submitOnWeb}
        />
        <InlineError message={error} align="center" />
      </View>
      <View style={styles.footer}>
        <Button
          label={editing ? 'save' : 'continue'}
          onPress={() => void save()}
          disabled={!complete}
          loading={saving}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  header: { paddingTop: 8, minHeight: 52 },
  content: { flex: 1, justifyContent: 'center', gap: 14 },
  footer: { paddingBottom: 12 },
});
