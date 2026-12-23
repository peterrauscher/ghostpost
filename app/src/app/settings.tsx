import { router } from 'expo-router';
import { Fingerprint, Mail, UserRound } from 'lucide-react-native';
import { Alert, Platform, StyleSheet, View } from 'react-native';

import { AppText, Button, NavHeader, Screen, SurfaceCard } from '@/components';
import { ListGroup, ListRow } from '@/components/ListRow';
import { useFailureToast } from '@/features/failure-toast';
import { useAuth } from '@/providers/auth-provider';
import { errorMessage } from '@/services/api/problem';
import { colors } from '@/theme';

export default function SettingsScreen() {
  const auth = useAuth();
  const reportFailure = useFailureToast();
  const user = auth.user;

  const confirmDelete = () => {
    if (Platform.OS === 'web') {
      if (
        globalThis.confirm(
          'Delete Ghostpost account? Access is revoked immediately and Ghostpost-held content is purged asynchronously.',
        )
      )
        void auth.deleteAccount().catch((cause: unknown) => {
          if (!reportFailure(cause))
            globalThis.alert(
              `Deletion failed: ${errorMessage(cause, 'Please retry.')}`,
            );
        });

      return;
    }

    Alert.alert(
      'Delete Ghostpost account?',
      'Access is revoked immediately. Ghostpost-held content is purged asynchronously.',
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Delete account',
          style: 'destructive',
          onPress: () =>
            void auth.deleteAccount().catch((cause: unknown) => {
              if (!reportFailure(cause))
                Alert.alert(
                  'Deletion failed',
                  errorMessage(cause, 'Please retry.'),
                );
            }),
        },
      ],
    );
  };

  return (
    <Screen tone="tint" scroll>
      <NavHeader
        title="settings"
        showCount={false}
        onBack={() =>
          router.canGoBack() ? router.back() : router.replace('/profile')
        }
      />
      <View style={styles.content}>
        <ListGroup title="Account">
          <ListRow
            icon={UserRound}
            title="Name"
            subtitle={user?.name ?? '—'}
            accessibilityLabel={`Name, ${user?.name ?? ''}`}
            onPress={() => router.push('/name')}
          />
          {user?.email ? (
            <ListRow icon={Mail} title="Email" subtitle={user.email} />
          ) : null}
          <ListRow
            icon={Fingerprint}
            title="Account ID"
            subtitle={user?.id ?? '—'}
          />
        </ListGroup>
        <SurfaceCard elevated={false}>
          <AppText variant="bodyRegular" color={colors.muted}>
            Review actions affect your Ghostpost copy only. Ghostpost never
            edits or deletes live platform content.
          </AppText>
        </SurfaceCard>
      </View>
      <View style={styles.footer}>
        <Button
          label="delete Ghostpost account"
          variant="danger"
          onPress={confirmDelete}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  content: { flex: 1, gap: 20, paddingTop: 12 },
  footer: { paddingTop: 16, paddingBottom: 12 },
});
