import { Image } from 'expo-image';
import { useRouter } from 'expo-router';
import { ArrowRight } from 'lucide-react-native';
import { useState } from 'react';
import { Platform, StyleSheet, View } from 'react-native';

import {
  AppText,
  AuditBanner,
  Button,
  FlagListRow,
  FlaggedPostsCard,
  FocusChip,
  GreetingHeader,
  RiskSummaryCard,
  Screen,
  SurfaceCard,
} from '@/components';
import { toggleValue } from '@/components/onboarding/OnboardingKit';
import {
  ConnectionPills,
  selectablePlatforms,
} from '@/components/PlatformPills';
import { InlineError } from '@/components/primitives/InlineError';
import { SkeletonBar } from '@/components/primitives/SkeletonBar';
import { postCheckProgress } from '@/domain/plan';
import type { PlatformId } from '@/domain/types';
import { useFailureToast } from '@/features/failure-toast';
import {
  useDashboardQuery,
  useOnboardingQuery,
  usePlatformCatalogQuery,
  useSubmitOnboardingMutation,
} from '@/features/hooks';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { errorMessage } from '@/services/api/problem';
import { isArchiveProcessing } from '@/services/api/types';
import { colors } from '@/theme';

export default function HomeScreen() {
  const lifecycle = useLifecycle();

  const uploaded = lifecycle.imports.some(
    (item) => item.status === 'ready' || isArchiveProcessing(item.status),
  );

  // Nothing to show until an archive exists. When the archive list failed to
  // load we can't tell, so the dashboard keeps its own load/error handling.
  if (
    lifecycle.gate === 'awaiting_import' &&
    !uploaded &&
    !lifecycle.archiveLoadFailed
  )
    return <ConnectAccounts />;

  return <Dashboard />;
}

function ConnectAccounts() {
  const router = useRouter();
  const onboarding = useOnboardingQuery();
  const catalog = usePlatformCatalogQuery();
  const save = useSubmitOnboardingMutation();
  const reportFailure = useFailureToast();
  const [selection, setSelection] = useState<PlatformId[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const platforms = catalog.data?.platforms;
  const saved = onboarding.data?.answers.platforms ?? [];
  const selected = selectablePlatforms(platforms, selection ?? saved);

  const start = async () => {
    const current = onboarding.data;

    if (!current || selected.length === 0 || save.isPending) return;
    setError(null);

    const changed =
      selected.length !== saved.length ||
      selected.some((id) => !saved.includes(id));

    try {
      if (changed)
        await save.mutateAsync({
          ...current,
          answers: { ...current.answers, platforms: selected },
        });
      // Scanning starts by uploading each selected platform's archive.
      router.navigate('/(tabs)/scan');
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setError(
          errorMessage(
            cause,
            'Could not save your accounts. Please try again.',
          ),
        );
    }
  };

  return (
    <Screen tone="welcome" scroll edges={['top']}>
      <View style={styles.connect}>
        <View style={styles.connectCopy}>
          <View accessible accessibilityRole="header">
            <AppText variant="display" align="center">
              Connect your
            </AppText>
            <AppText variant="display" color={colors.accentDeep} align="center">
              social media
            </AppText>
          </View>
          <AppText
            variant="bodyLg"
            weight="500"
            color={colors.muted}
            align="center">
            Select at least 1 social media account that you want scanned.
          </AppText>
        </View>
        <View
          pointerEvents="none"
          accessibilityElementsHidden
          importantForAccessibility="no-hide-descendants">
          <Image
            source={require('@/assets/images/ghosts/connect-ghost-suit.png')}
            contentFit="contain"
            style={styles.connectArt}
          />
        </View>
        {catalog.isError ? (
          <View style={styles.catalogError}>
            <AppText color={colors.riskHighText} align="center">
              Could not load social accounts.
            </AppText>
            <Button
              label="Try again"
              variant="secondary"
              onPress={() => void catalog.refetch()}
            />
          </View>
        ) : (
          <ConnectionPills
            catalog={platforms}
            selected={selected}
            onToggle={(id) => setSelection(toggleValue(selected, id))}
          />
        )}
        <View style={styles.connectAction}>
          <Button
            label="Start scan"
            icon={ArrowRight}
            disabled={selected.length === 0}
            loading={save.isPending}
            onPress={() => void start()}
          />
          <InlineError message={error} align="center" />
        </View>
      </View>
    </Screen>
  );
}

function Dashboard() {
  const router = useRouter();
  const dashboard = useDashboardQuery();
  const data = dashboard.data;

  if (dashboard.isPending) {
    return (
      <Screen tone="tint" padded={false} edges={['top']} scroll>
        <View
          style={styles.content}
          accessibilityRole="progressbar"
          accessibilityLabel="Loading dashboard">
          <View style={styles.loadingGreeting}>
            <SkeletonBar width="55%" height={30} />
            <SkeletonBar width={40} height={40} />
          </View>
          <SurfaceCard style={styles.loadingAudit}>
            <SkeletonBar width="40%" height={16} />
            <SkeletonBar width="64%" height={48} />
            <SkeletonBar width={104} height={30} />
          </SurfaceCard>
          <SkeletonBar width={128} height={34} />
          <SurfaceCard style={styles.loadingPreview}>
            <SkeletonBar width={96} height={24} />
            <SkeletonBar width="90%" height={48} />
            <SkeletonBar width="82%" height={48} />
            <SkeletonBar width="86%" height={48} />
          </SurfaceCard>
          <SurfaceCard style={styles.loadingGauge}>
            <SkeletonBar width={104} height={16} />
            <SkeletonBar width={72} height={72} />
          </SurfaceCard>
        </View>
      </Screen>
    );
  }

  if (!data) {
    return (
      <Screen tone="tint" edges={Platform.OS === 'web' ? ['top'] : undefined}>
        <View style={styles.center}>
          <AppText color={colors.riskHighText}>
            Couldn&apos;t load dashboard.
          </AppText>
          <AppText
            accessibilityRole={Platform.OS === 'web' ? 'button' : undefined}
            color={colors.accent}
            onPress={() => dashboard.refetch()}>
            Try again
          </AppText>
        </View>
      </Screen>
    );
  }

  const count = data.risk.flaggedCount;

  const partialLabel = postCheckProgress(
    data.scannedPostCount,
    data.totalEligiblePostCount,
  );

  const auditHeadline = data.auditHeadline;

  return (
    <Screen tone="tint" padded={false} edges={['top']} scroll>
      <View style={styles.content}>
        <GreetingHeader
          name={data.user.greetingName}
          onAvatarPress={() => router.navigate('/(tabs)/profile')}
        />
        <AuditBanner
          headline={auditHeadline}
          onReview={count > 0 ? () => router.navigate('/review') : undefined}
        />
        {data.focusAreas.length > 0 ? (
          <View style={styles.chips}>
            {data.focusAreas.map((chip) => (
              <FocusChip
                key={chip.id}
                label={chip.label}
                symbol={chip.symbol}
              />
            ))}
          </View>
        ) : null}
        <FlaggedPostsCard count={count}>
          {data.flaggedPreview.length === 0 ? (
            <AppText variant="caption" color={colors.muted}>
              {partialLabel
                ? `No flagged posts found — ${partialLabel}.`
                : 'No flagged posts to review.'}
            </AppText>
          ) : (
            data.flaggedPreview.map((post) => (
              <FlagListRow
                key={post.id}
                post={post}
                onPress={() => router.navigate(`/review/${post.id}`)}
              />
            ))
          )}
        </FlaggedPostsCard>
        <RiskSummaryCard
          level={data.risk.level}
          flaggedCount={count}
          gaugeSweep={data.risk.gaugeSweep}
          partialLabel={partialLabel}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
    gap: 10,
  },
  content: {
    paddingHorizontal: 16,
    gap: 12,
    paddingBottom: 24,
  },
  loadingGreeting: {
    minHeight: 46,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
  },
  loadingAudit: { minHeight: 208, justifyContent: 'space-between' },
  loadingPreview: { gap: 6 },
  loadingGauge: { gap: 8 },
  chips: {
    flexDirection: 'row',
    gap: 8,
    flexWrap: 'wrap',
  },
  connect: {
    flexGrow: 1,
    justifyContent: 'center',
    alignItems: 'center',
    gap: 24,
    paddingVertical: 24,
  },
  connectCopy: { gap: 10, maxWidth: 360 },
  connectArt: { width: 168, height: 168 },
  catalogError: { alignItems: 'center', gap: 12, minHeight: 116 },
  connectAction: { alignSelf: 'stretch', gap: 6 },
});
