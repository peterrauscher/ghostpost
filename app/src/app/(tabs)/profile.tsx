import { useRouter } from 'expo-router';
import {
  FileArchive,
  FileText,
  LogOut,
  MessageCircle,
  Settings,
  ShieldCheck,
  Zap,
} from 'lucide-react-native';
import { useState } from 'react';
import { Alert, Linking, Platform, StyleSheet, View } from 'react-native';

import { AppText, Screen } from '@/components';
import { GhostAvatar } from '@/components/HomeHeader';
import { ListGroup, ListRow } from '@/components/ListRow';
import { toggleValue } from '@/components/onboarding/OnboardingKit';
import { planLimitsText, planName } from '@/domain/plan';
import {
  ConnectionPills,
  selectablePlatforms,
} from '@/components/PlatformPills';
import type { PlatformId } from '@/domain/types';
import { useFailureToast } from '@/features/failure-toast';
import {
  useOnboardingQuery,
  usePlatformCatalogQuery,
  useSubmitOnboardingMutation,
} from '@/features/hooks';
import { useAuth } from '@/providers/auth-provider';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { useToast } from '@/providers/toast-provider';
import { errorMessage } from '@/services/api/problem';
import type { Entitlement } from '@/services/api/types';
import { colors } from '@/theme';

const SITE = 'https://getghostpost.com';
const SUPPORT_EMAIL = 'hello@getghostpost.com';

const mail = (subject: string) =>
  `mailto:${SUPPORT_EMAIL}?subject=${encodeURIComponent(subject)}`;

function planSummary(entitlement: Entitlement | undefined, failed: boolean) {
  if (!entitlement)
    return failed
      ? { title: 'Your plan', detail: 'Could not load plan limits.' }
      : { title: 'Your plan', detail: 'Loading…' };

  const left = entitlement.capabilities.rescansRemaining;
  const limits = planLimitsText(entitlement);

  const scans =
    left === null
      ? 'Unlimited scans'
      : `${left} ${left === 1 ? 'scan' : 'scans'} left`;

  return {
    title: planName(entitlement),
    detail: `${limits} · ${scans}`,
  };
}

export default function ProfileScreen() {
  const router = useRouter();
  const auth = useAuth();
  const lifecycle = useLifecycle();
  const onboarding = useOnboardingQuery();
  const catalog = usePlatformCatalogQuery();
  const save = useSubmitOnboardingMutation();
  const showToast = useToast();
  const reportFailure = useFailureToast();
  // The selection being saved, shown until the server confirms or refuses it.
  const [pending, setPending] = useState<PlatformId[] | null>(null);

  const platforms = catalog.data?.platforms;

  const selected = selectablePlatforms(
    platforms,
    pending ?? onboarding.data?.answers.platforms ?? [],
  );

  const plan = planSummary(
    lifecycle.entitlement,
    lifecycle.entitlementLoadFailed,
  );

  const toggle = async (id: PlatformId) => {
    const current = onboarding.data;

    if (!current || save.isPending) return;
    const next = toggleValue(selected, id);

    const platformLimit =
      lifecycle.entitlement?.capabilities.platformLimit ?? null;

    if (next.length === 0) {
      showToast({
        tone: 'error',
        title: 'Keep at least one account',
        message: 'Ghostpost needs an account to scan.',
      });

      return;
    }

    if (
      platformLimit !== null &&
      next.length > platformLimit &&
      !selected.includes(id)
    ) {
      showToast({
        tone: 'error',
        title: `${planName(lifecycle.entitlement)} includes ${platformLimit} platforms`,
        message: 'Remove one platform before adding another.',
      });

      return;
    }

    setPending(next);

    try {
      await save.mutateAsync({
        ...current,
        answers: { ...current.answers, platforms: next },
      });
      showToast({ tone: 'success', title: 'Accounts updated' });
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        showToast({
          tone: 'error',
          title: 'Couldn’t update accounts',
          message: errorMessage(cause, 'Please try again.'),
        });
    } finally {
      setPending(null);
    }
  };

  const confirmLogout = () => {
    if (Platform.OS === 'web') {
      if (
        globalThis.confirm(
          'Log out? Ghostpost will revoke this session before clearing local data.',
        )
      )
        void auth
          .signOut()
          .catch(() =>
            globalThis.alert(
              'Log out failed. You are still signed in; please retry.',
            ),
          );

      return;
    }

    Alert.alert(
      'Log out?',
      'Ghostpost will revoke this session before clearing local data.',
      [
        { text: 'Cancel', style: 'cancel' },
        {
          text: 'Log out',
          onPress: () =>
            void auth.signOut().catch(() =>
              Alert.alert(
                'Could not revoke session',
                'Retry, or sign out locally. A local-only sign-out may leave the server session active until it expires.',
                [
                  { text: 'Retry' },
                  {
                    text: 'Sign out locally',
                    style: 'destructive',
                    onPress: () => void auth.localOnlySignOut(),
                  },
                ],
              ),
            ),
        },
      ],
    );
  };

  const open = (url: string) => void Linking.openURL(url);

  return (
    <Screen
      tone="welcome"
      scroll
      edges={Platform.OS === 'web' ? ['top'] : undefined}>
      <View style={styles.identity}>
        <GhostAvatar size={96} />
        <View style={styles.names}>
          <AppText accessibilityRole="header" variant="title" align="center">
            {auth.user?.firstName ?? auth.user?.name ?? 'Your profile'}
          </AppText>
          {auth.user?.email ? (
            <AppText variant="bodyRegular" color={colors.muted} align="center">
              {auth.user.email}
            </AppText>
          ) : null}
        </View>
        <ConnectionPills
          catalog={platforms}
          selected={selected}
          disabled={save.isPending || !onboarding.data}
          onToggle={(id) => void toggle(id)}
        />
      </View>

      <View style={styles.divider} />

      <View style={styles.sections}>
        <ListGroup title="Subscription">
          <ListRow
            icon={Zap}
            tone="accent"
            title={plan.title}
            subtitle={plan.detail}
            accessibilityLabel={`Manage subscription, ${plan.title}`}
            onPress={() => open(mail('Manage my Ghostpost subscription'))}
          />
        </ListGroup>

        <ListGroup>
          <ListRow
            icon={FileArchive}
            title="Your archives"
            subtitle="Upload or replace ZIP exports"
            onPress={() => router.navigate('/(tabs)/scan')}
          />
          <ListRow
            icon={Settings}
            title="Settings"
            onPress={() => router.push('/settings')}
          />
          <ListRow
            icon={MessageCircle}
            title="Support"
            subtitle={SUPPORT_EMAIL}
            onPress={() => open(mail('Ghostpost support'))}
          />
        </ListGroup>

        <ListGroup>
          <ListRow
            icon={ShieldCheck}
            title="Privacy policy"
            onPress={() => open(`${SITE}/privacy`)}
          />
          <ListRow
            icon={FileText}
            title="Terms of service"
            onPress={() => open(`${SITE}/terms`)}
          />
        </ListGroup>

        <ListGroup>
          <ListRow
            icon={LogOut}
            tone="danger"
            title="Sign out"
            onPress={confirmLogout}
          />
        </ListGroup>
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  identity: { alignItems: 'center', gap: 16, paddingTop: 16 },
  names: { alignItems: 'center', gap: 2 },
  divider: {
    height: 1,
    backgroundColor: colors.separator,
    marginTop: 28,
    marginBottom: 20,
  },
  sections: { gap: 20, paddingBottom: 24 },
});
