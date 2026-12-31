import * as Crypto from 'expo-crypto';
import * as DocumentPicker from 'expo-document-picker';
import { Image } from 'expo-image';
import { router } from 'expo-router';
import { ArrowRight, FileUp, Plus, ShieldCheck } from 'lucide-react-native';
import { useEffect, useRef, useState } from 'react';
import {
  Platform,
  Pressable,
  StyleSheet,
  useWindowDimensions,
  View,
} from 'react-native';

import { AppText, Button, Screen, SurfaceCard } from '@/components';
import { DisclosureConsent } from '@/components/DisclosureConsent';
import { InlineError } from '@/components/primitives/InlineError';
import { PendingMark } from '@/components/primitives/PendingMark';
import { PlatformIcon } from '@/components/PlatformIcon';
import {
  PLATFORM_DISPLAY_LABELS,
  PLATFORM_DISPLAY_ORDER,
} from '@/components/PlatformPills';
import { formatCount } from '@/domain/format';
import { planLimitsText, planName, scanSummaryText } from '@/domain/plan';
import type { PlatformId } from '@/domain/types';
import {
  useCoverageQuery,
  useDashboardQuery,
  useOnboardingQuery,
  usePlatformCatalogQuery,
  useStartScanMutation,
  useSubmitOnboardingMutation,
} from '@/features/hooks';
import { useFailureToast } from '@/features/failure-toast';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { api } from '@/services/api';
import {
  bodyFromPickerAsset,
  putArchiveBytes,
} from '@/services/api/archive-upload';
import { errorMessage } from '@/services/api/problem';
import {
  isArchiveProcessing,
  type CoveragePlatform,
} from '@/services/api/types';
import { colors, radii, typography } from '@/theme';

type PillTone = 'ready' | 'error' | 'pending' | 'busy' | 'idle';

const pillTones: Record<PillTone, { backgroundColor: string; color: string }> =
  {
    ready: { backgroundColor: colors.riskLowBg, color: colors.riskLowText },
    error: { backgroundColor: colors.riskHighBg, color: colors.riskHighText },
    pending: { backgroundColor: colors.accentSoft, color: colors.accentDeep },
    busy: {
      backgroundColor: colors.riskMediumBg,
      color: colors.riskMediumText,
    },
    idle: { backgroundColor: colors.tagBg, color: colors.muted },
  };

function formatCoverageDate(value: string) {
  const date = new Date(value);

  if (Number.isNaN(date.getTime())) return 'date unavailable';

  return new Intl.DateTimeFormat(undefined, {
    month: 'short',
    day: 'numeric',
    year: 'numeric',
    timeZone: 'UTC',
  }).format(date);
}

function coverageSummary(entry: CoveragePlatform) {
  const count = `${formatCount(entry.itemCount)} ${entry.itemCount === 1 ? 'item' : 'items'}`;

  if (!entry.earliest || !entry.latest) return `${count} · date unavailable`;

  const earliest = formatCoverageDate(entry.earliest);
  const latest = formatCoverageDate(entry.latest);
  const range = earliest === latest ? earliest : `${earliest} – ${latest}`;

  return entry.undatedCount > 0
    ? `${count} · ${range} · ${formatCount(entry.undatedCount)} undated`
    : `${count} · ${range}`;
}

function StatusPill({ label, tone }: { label: string; tone: PillTone }) {
  const palette = pillTones[tone];

  return (
    <View style={[styles.pill, { backgroundColor: palette.backgroundColor }]}>
      <AppText variant="label" color={palette.color}>
        {label}
      </AppText>
    </View>
  );
}

export default function ScanTabScreen() {
  const { width, fontScale } = useWindowDimensions();
  const wide = width >= 720;
  const tight = width < 360;
  const dropzoneTitleSlot = typography.body.lineHeight * 2 * fontScale;
  const dropzoneCaptionSlot = typography.caption.lineHeight * 2 * fontScale;

  const onboarding = useOnboardingQuery();
  const catalog = usePlatformCatalogQuery();
  const lifecycle = useLifecycle();
  const coverage = useCoverageQuery();
  const dashboard = useDashboardQuery();
  const startScan = useStartScanMutation();
  const save = useSubmitOnboardingMutation();
  const reportFailure = useFailureToast();

  const orderPlatforms = (items: { id: PlatformId; label: string }[]) =>
    items
      .slice()
      .sort(
        (a, b) =>
          PLATFORM_DISPLAY_ORDER.indexOf(a.id) -
          PLATFORM_DISPLAY_ORDER.indexOf(b.id),
      );

  const supported = orderPlatforms(
    (catalog.data?.platforms ?? [])
      .filter((item) => item.archiveEnabled)
      .map((item) => ({
        id: item.id,
        label: PLATFORM_DISPLAY_LABELS[item.id] ?? item.label,
      })),
  );

  const upcoming = orderPlatforms(
    (catalog.data?.platforms ?? [])
      .filter((item) => !item.archiveEnabled)
      .map((item) => ({
        id: item.id,
        label: PLATFORM_DISPLAY_LABELS[item.id] ?? item.label,
      })),
  );

  const [busy, setBusy] = useState<PlatformId | null>(null);

  const [messages, setMessages] = useState<Partial<Record<PlatformId, string>>>(
    {},
  );

  const [errors, setErrors] = useState<Partial<Record<PlatformId, string>>>({});

  const [actionError, setActionError] = useState<string | null>(null);

  const [savingPlatform, setSavingPlatform] = useState<PlatformId | null>(null);

  const [focused, setFocused] = useState<PlatformId | null>(null);
  const operation = useRef(false);

  const selected =
    onboarding.data?.answers.platforms.filter((id) =>
      supported.some((item) => item.id === id),
    ) ?? [];

  const consented =
    onboarding.data?.answers.disclosureConsent.accepted === true;

  const platformCards: { id: PlatformId; label: string }[] =
    onboarding.data && catalog.data ? supported : [];

  const readyPlatforms = new Set(
    lifecycle.imports
      .filter((item) => item.status === 'ready')
      .map((item) => item.platform),
  );

  const readyImportIds = lifecycle.imports
    .filter((item) => item.status === 'ready')
    .map((item) => item.id)
    .join(',');

  const lastReadyImportIds = useRef(readyImportIds);
  const refetchCoverage = coverage.refetch;

  useEffect(() => {
    if (lastReadyImportIds.current === readyImportIds) return;
    lastReadyImportIds.current = readyImportIds;
    void refetchCoverage();
  }, [readyImportIds, refetchCoverage]);

  const coverageByPlatform = new Map(
    (coverage.data?.platforms ?? []).map((entry) => [entry.platform, entry]),
  );

  const entitlement = lifecycle.entitlement;
  const platformLimit = entitlement?.capabilities.platformLimit ?? null;
  const postLimit = entitlement?.capabilities.postLimit ?? null;

  const totalPosts = selected.reduce(
    (sum, id) => sum + (coverageByPlatform.get(id)?.eligibleCount ?? 0),
    0,
  );

  const entitlementLoadFailed = lifecycle.entitlementLoadFailed;
  const planReady = entitlement !== undefined;

  const countReady =
    coverage.data !== undefined &&
    !coverage.isFetching &&
    !coverage.isError &&
    selected.every((id) => coverageByPlatform.has(id));

  const summaryReady = planReady && countReady;
  const hasFinishedScan = dashboard.data?.scanId != null;

  const allReady =
    selected.length > 0 && selected.every((id) => readyPlatforms.has(id));

  const locked =
    busy !== null ||
    save.isPending ||
    startScan.isPending ||
    onboarding.isPending ||
    catalog.isPending ||
    lifecycle.loading ||
    lifecycle.archiveLoadFailed;

  const missing = selected.filter((id) => !readyPlatforms.has(id));

  const selectedProcessing = lifecycle.imports.some(
    (item) =>
      selected.some((id) => id === item.platform) &&
      isArchiveProcessing(item.status),
  );

  let hint = 'Your selected archives are ready.';

  if (lifecycle.archiveLoadFailed) {
    hint = 'Retry loading archives to check whether they are ready.';
  } else if (selected.length === 0) {
    const labels = supported.map((item) => item.label);
    hint =
      labels.length > 0
        ? `Add ${labels.join(' or ')} to include a platform in your scan.`
        : 'Add a platform to include it in your scan.';
  } else if (!consented) {
    hint = 'Accept the privacy consent to continue.';
  } else if (selectedProcessing) {
    hint = 'Waiting for your archives to finish processing.';
  } else if (missing.length > 0) {
    const labels = missing.map(
      (id) => supported.find((item) => item.id === id)?.label ?? id,
    );

    hint = `Upload a ZIP for ${labels.join(' and ')} to start.`;
  } else if (!planReady) {
    hint = entitlementLoadFailed
      ? 'Retry loading your plan limits to start.'
      : 'Loading your plan limits.';
  } else if (!countReady) {
    hint = coverage.isError
      ? 'Retry loading coverage to see your post count.'
      : 'Loading your post count.';
  }

  const upload = async (platform: PlatformId) => {
    if (operation.current || locked || !consented) return;
    operation.current = true;
    setBusy(platform);
    setActionError(null);
    setErrors((current) => ({ ...current, [platform]: undefined }));
    setMessages((current) => ({
      ...current,
      [platform]: 'Choose your ZIP export…',
    }));

    try {
      const result = await DocumentPicker.getDocumentAsync({
        type: ['application/zip', 'application/x-zip-compressed'],
        copyToCacheDirectory: true,
        multiple: false,
      });

      if (result.canceled) return;
      const asset = result.assets[0];

      if (!asset?.size)
        throw new Error(
          'The selected file has no readable size. Choose another ZIP.',
        );
      setMessages((current) => ({
        ...current,
        [platform]: 'Reserving private upload…',
      }));

      const reserve = await api.reserveArchiveImport(
        {
          platform,
          contentLength: asset.size,
          contentType: asset.mimeType || 'application/zip',
        },
        Crypto.randomUUID(),
      );

      setMessages((current) => ({
        ...current,
        [platform]: 'Uploading directly to private storage…',
      }));
      await putArchiveBytes(reserve.upload, bodyFromPickerAsset(asset));
      setMessages((current) => ({
        ...current,
        [platform]: 'Verifying and processing archive…',
      }));
      await api.completeArchiveImport(reserve.id, Crypto.randomUUID());

      try {
        await lifecycle.refetch();
      } catch {
        setActionError(
          'Your archive uploaded, but refreshing its status failed. It will update after your next visit.',
        );
      }
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setErrors((current) => ({
          ...current,
          [platform]: errorMessage(
            cause,
            'Upload failed. Choose your ZIP to retry.',
          ),
        }));
    } finally {
      setMessages((current) => ({ ...current, [platform]: undefined }));
      setBusy(null);
      operation.current = false;
    }
  };

  const addPlatform = async (platform: PlatformId) => {
    if (!onboarding.data || operation.current || locked) return;

    if (
      platformLimit !== null &&
      !selected.includes(platform) &&
      selected.length >= platformLimit
    ) {
      setActionError(
        `${planName(entitlement)} includes ${platformLimit} platforms. Remove one in Profile before adding another.`,
      );

      return;
    }

    operation.current = true;
    setSavingPlatform(platform);
    setActionError(null);

    try {
      await save.mutateAsync({
        ...onboarding.data,
        answers: {
          ...onboarding.data.answers,
          platforms: [
            ...new Set([...onboarding.data.answers.platforms, platform]),
          ],
        },
      });
      await lifecycle.refetch();
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setActionError(
          errorMessage(cause, 'Could not add the platform. Please try again.'),
        );
    } finally {
      setSavingPlatform(null);
      operation.current = false;
    }
  };

  const acceptDisclosure = async (accepted: boolean) => {
    if (!onboarding.data || operation.current || locked) return;
    operation.current = true;
    setActionError(null);

    try {
      await save.mutateAsync({
        ...onboarding.data,
        answers: {
          ...onboarding.data.answers,
          disclosureConsent: {
            ...onboarding.data.answers.disclosureConsent,
            accepted,
          },
        },
      });
      await lifecycle.refetch();
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setActionError(
          errorMessage(cause, 'Could not save consent. Please try again.'),
        );
    } finally {
      operation.current = false;
    }
  };

  const begin = async () => {
    if (
      !allReady ||
      !consented ||
      !summaryReady ||
      locked ||
      operation.current ||
      selectedProcessing
    )
      return;
    operation.current = true;
    setActionError(null);

    try {
      const ids = lifecycle.imports
        .filter(
          (item) =>
            item.status === 'ready' &&
            selected.some((platform) => platform === item.platform),
        )
        .map((item) => item.id);

      const scan = await startScan.mutateAsync(ids);
      router.replace({ pathname: '/scan', params: { scanId: scan.id } });
    } catch (cause: unknown) {
      if (!reportFailure(cause))
        setActionError(
          errorMessage(cause, 'Could not start your scan. Please try again.'),
        );
    } finally {
      operation.current = false;
    }
  };

  return (
    <Screen
      tone="welcome"
      scroll
      edges={Platform.OS === 'web' ? ['top'] : undefined}>
      <View style={[styles.page, wide && styles.pageWide]}>
        <View style={styles.header}>
          <View style={[styles.hero, wide && styles.heroWide]}>
            <View style={styles.heroCopy}>
              <View accessible accessibilityRole="header">
                <AppText
                  variant="display"
                  style={[
                    styles.title,
                    tight && styles.titleTight,
                    wide && styles.titleWide,
                  ]}>
                  scan your
                </AppText>
                <AppText
                  variant="display"
                  color={colors.accentDeep}
                  style={[
                    styles.title,
                    tight && styles.titleTight,
                    wide && styles.titleWide,
                  ]}>
                  social data
                </AppText>
              </View>
            </View>
            <View
              pointerEvents="none"
              accessibilityElementsHidden
              importantForAccessibility="no-hide-descendants"
              style={[styles.art, wide && styles.artWide]}>
              <Image
                source={require('@/assets/images/ghosts/scan-upload-ghost.png')}
                contentFit="contain"
                style={styles.ghost}
              />
            </View>
          </View>
          <AppText color={colors.muted} style={styles.subtitle}>
            Upload your exported data so we can analyze your posts, comments,
            and more.
          </AppText>
        </View>

        {onboarding.isPending || catalog.isPending || lifecycle.loading ? (
          <View style={styles.loading}>
            <PendingMark />
            <AppText color={colors.muted}>Loading your archives…</AppText>
          </View>
        ) : null}
        {onboarding.isError ? (
          <SurfaceCard style={[styles.card, wide && styles.cardWide]}>
            <AppText accessibilityRole="alert">
              Could not load your platform selections.
            </AppText>
            <Button
              label="Retry loading"
              onPress={() => void onboarding.refetch()}
            />
          </SurfaceCard>
        ) : null}
        {catalog.isError ? (
          <SurfaceCard style={[styles.card, wide && styles.cardWide]}>
            <AppText accessibilityRole="alert">
              Could not load social accounts.
            </AppText>
            <Button
              label="Retry loading"
              onPress={() => void catalog.refetch()}
            />
          </SurfaceCard>
        ) : null}
        {lifecycle.archiveLoadFailed ? (
          <SurfaceCard style={[styles.card, wide && styles.cardWide]}>
            <AppText accessibilityRole="alert">
              Could not load your archives.
            </AppText>
            <Button
              label="Retry loading archives"
              onPress={() => void lifecycle.refetch()}
            />
          </SurfaceCard>
        ) : null}
        {coverage.isError ? (
          <SurfaceCard style={[styles.card, wide && styles.cardWide]}>
            <AppText accessibilityRole="alert">
              Could not load your coverage.
            </AppText>
            <Button
              label="Retry loading coverage"
              onPress={() => void coverage.refetch()}
            />
          </SurfaceCard>
        ) : null}
        {entitlementLoadFailed ? (
          <SurfaceCard style={[styles.card, wide && styles.cardWide]}>
            <AppText accessibilityRole="alert">
              Could not load your plan limits.
            </AppText>
            <Button
              label="Retry loading plan"
              onPress={() => void lifecycle.refetch()}
            />
          </SurfaceCard>
        ) : null}

        {platformCards.map(({ id, label }) => {
          const isSelected = selected.includes(id);

          const imports = lifecycle.imports.filter(
            (item) => item.platform === id,
          );

          const ready = imports.some((item) => item.status === 'ready');

          const processing = imports.some((item) =>
            isArchiveProcessing(item.status),
          );

          const failed =
            !ready &&
            !processing &&
            imports.some(
              (item) => item.status === 'failed' || item.status === 'rejected',
            );

          const error = errors[id];

          const failedImports = imports.filter(
            (item) => item.status === 'failed' || item.status === 'rejected',
          );

          const failedImport = failedImports.reduce<
            (typeof failedImports)[number] | undefined
          >((latest, item) => {
            if (!latest) return item;

            const latestTime = latest.createdAt
              ? Date.parse(latest.createdAt)
              : Number.NaN;

            const itemTime = item.createdAt
              ? Date.parse(item.createdAt)
              : Number.NaN;

            if (Number.isNaN(latestTime) || Number.isNaN(itemTime)) {
              return item;
            }

            return itemTime >= latestTime ? item : latest;
          }, undefined);

          const failedMessage =
            failed && failedImport?.errorCode === 'html_export'
              ? 'Meta HTML exports are not supported. In Accounts Center, choose Download your information and select JSON instead of HTML, then upload the new ZIP.'
              : null;

          const uploading = busy === id;
          const adding = savingPlatform === id;
          const disabled = locked || (isSelected && (processing || !consented));
          const platformCoverage = coverageByPlatform.get(id);

          const status = (
            uploading
              ? { label: 'Uploading', tone: 'busy' }
              : error
                ? { label: 'Try again', tone: 'error' }
                : processing
                  ? { label: 'Processing', tone: 'busy' }
                  : ready
                    ? { label: 'Ready to scan', tone: 'ready' }
                    : failed
                      ? { label: 'Upload failed', tone: 'error' }
                      : !consented && isSelected
                        ? { label: 'Consent needed', tone: 'pending' }
                        : isSelected
                          ? { label: 'Needs export', tone: 'pending' }
                          : { label: 'Not selected', tone: 'idle' }
          ) satisfies { label: string; tone: PillTone };

          let dropzoneTitle = 'Choose a ZIP file';
          let dropzoneHint = `Select your ${label} export.`;
          let dropzoneCaption = 'Only ZIP files are accepted.';

          if (uploading) {
            dropzoneTitle = messages[id] ?? 'Preparing your upload…';
            dropzoneHint = 'Keep this screen open while the upload runs.';
            dropzoneCaption = `${label} ZIP`;
          } else if (processing) {
            dropzoneTitle = 'Processing your archive…';
            dropzoneHint = 'This usually takes a couple of minutes.';
            dropzoneCaption = `${label} ZIP`;
          } else if (error || failed) {
            dropzoneTitle = 'Retry upload';
            dropzoneHint = `Choose a fresh ${label} export.`;
          } else if (ready) {
            dropzoneTitle = 'Add newer ZIP';
            dropzoneHint = `Choose a newer ${label} export.`;
            dropzoneCaption =
              'A newer export merges with what is already imported.';
          } else if (!isSelected) {
            dropzoneTitle = adding ? `Adding ${label}…` : `Add ${label}`;
            dropzoneHint = 'Include this platform in your scan.';
            dropzoneCaption = 'You’ll need a ZIP export.';
          } else if (!consented) {
            dropzoneTitle = 'Consent required to upload';
            dropzoneHint = 'Use the privacy consent below.';
          }

          return (
            <SurfaceCard
              key={id}
              elevated={false}
              style={[styles.card, wide && styles.cardWide]}>
              <View style={styles.platformRow}>
                <PlatformIcon platform={id} size={38} />
                <View style={styles.platformCopy}>
                  <View style={styles.nameRow}>
                    <AppText variant="headline">{label}</AppText>
                    <StatusPill label={status.label} tone={status.tone} />
                  </View>
                  <AppText color={colors.muted} style={styles.platformNote}>
                    Data archive (ZIP)
                  </AppText>
                </View>
              </View>

              {platformCoverage ? (
                <View style={styles.coverage}>
                  <AppText variant="caption" color={colors.muted}>
                    Imported coverage
                  </AppText>
                  <AppText
                    variant="bodyRegular"
                    color={colors.fg}
                    style={styles.coverageText}>
                    {coverageSummary(platformCoverage)}
                  </AppText>
                </View>
              ) : null}

              <Pressable
                accessibilityRole="button"
                accessibilityLabel={
                  isSelected
                    ? `${ready ? 'Add newer' : 'Choose'} ${label} ZIP export`
                    : `Add ${label}`
                }
                accessibilityHint={
                  !isSelected
                    ? undefined
                    : !consented
                      ? 'Accept the privacy consent below to enable uploads'
                      : processing
                        ? 'Wait until the current archive finishes processing'
                        : 'Opens the file picker; the archive uploads directly to private storage'
                }
                accessibilityState={{
                  disabled,
                  busy: uploading || processing || adding,
                }}
                disabled={disabled}
                onFocus={
                  Platform.OS !== 'web' ? () => setFocused(id) : undefined
                }
                onBlur={
                  Platform.OS !== 'web' ? () => setFocused(null) : undefined
                }
                onPress={() => void (isSelected ? upload(id) : addPlatform(id))}
                style={({ pressed }) => [
                  styles.dropzone,
                  wide && styles.dropzoneWide,
                  focused === id && styles.focused,
                  pressed && styles.pressed,
                  disabled && styles.disabled,
                ]}>
                <View style={styles.dropzoneIcon}>
                  {uploading || processing || adding ? (
                    <PendingMark />
                  ) : isSelected ? (
                    <FileUp size={24} color={colors.accent} />
                  ) : (
                    <Plus size={24} color={colors.accent} />
                  )}
                </View>
                <View
                  style={[
                    styles.dropzoneText,
                    { minHeight: dropzoneTitleSlot + dropzoneCaptionSlot },
                  ]}>
                  <AppText
                    variant="body"
                    color={colors.accentDeep}
                    accessibilityLiveRegion="polite">
                    {dropzoneTitle}
                  </AppText>
                  <AppText
                    variant="caption"
                    color={disabled ? colors.inactiveInk : colors.muted}>
                    {dropzoneHint}
                  </AppText>
                </View>
              </Pressable>

              <View style={{ minHeight: dropzoneCaptionSlot }}>
                {error || failed ? (
                  <AppText
                    accessibilityRole="alert"
                    variant="caption"
                    color={colors.riskHighText}>
                    {error ??
                      failedMessage ??
                      `This archive could not be processed. Choose a fresh ${label} export to retry.`}
                  </AppText>
                ) : (
                  <AppText variant="caption" color={colors.muted}>
                    {dropzoneCaption}
                  </AppText>
                )}
              </View>
            </SurfaceCard>
          );
        })}

        {upcoming.map(({ id, label }) => (
          <SurfaceCard
            key={id}
            elevated={false}
            style={[styles.compactCard, wide && styles.cardWide]}>
            <PlatformIcon platform={id} size={32} />
            <View style={[styles.nameRow, styles.moreCopy]}>
              <AppText variant="headline">{label}</AppText>
              <StatusPill label="Coming soon" tone="pending" />
            </View>
          </SurfaceCard>
        ))}

        <View style={styles.scanAction}>
          <View style={styles.privacyTitle}>
            <ShieldCheck size={18} color={colors.accentDeep} />
            <AppText variant="body">Your data stays private</AppText>
          </View>
          <AppText variant="caption" color={colors.muted}>
            Full exports may contain private content. Ghostpost opens
            allowlisted text only and sends minimized text to the approved model
            provider. Raw archives are deleted immediately after processing,
            with a 24-hour fallback. Results stay in your account. Review
            actions never edit live platform content.
          </AppText>
          {onboarding.data && !consented ? (
            <View
              style={locked ? styles.consentLocked : undefined}
              pointerEvents={locked ? 'none' : 'auto'}>
              <DisclosureConsent
                accepted={consented}
                onChange={(accepted) => void acceptDisclosure(accepted)}
              />
            </View>
          ) : null}
          {entitlement && planLimitsText(entitlement) ? (
            <AppText variant="caption" color={colors.muted}>
              {`${planName(entitlement)}: ${planLimitsText(entitlement)}`}
            </AppText>
          ) : null}
          {summaryReady && selected.length > 0 ? (
            <AppText variant="caption" color={colors.muted}>
              {`${scanSummaryText(totalPosts, postLimit)}${hasFinishedScan ? ' Your dashboard will then show this scan instead of your last one.' : ''}`}
            </AppText>
          ) : null}
          {onboarding.data ? <InlineError message={actionError} /> : null}
          <Button
            label="Start private scan"
            icon={ArrowRight}
            disabled={
              !allReady ||
              !consented ||
              !summaryReady ||
              locked ||
              selectedProcessing
            }
            loading={startScan.isPending}
            onPress={() => void begin()}
          />
          <AppText variant="caption" align="center" color={colors.muted}>
            {hint}
          </AppText>
        </View>
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  page: { gap: 18, paddingTop: 18, paddingBottom: 28 },
  pageWide: { gap: 20, paddingTop: 32 },
  header: { gap: 8 },
  hero: { flexDirection: 'row', alignItems: 'center', minHeight: 118 },
  heroWide: { minHeight: 140 },
  heroCopy: { flex: 1, minWidth: 0, zIndex: 1 },
  title: { fontSize: 34, lineHeight: 37, letterSpacing: -1.2 },
  titleTight: { fontSize: 31, lineHeight: 34 },
  titleWide: { fontSize: 38, lineHeight: 42 },
  art: { width: '36%', maxWidth: 104, height: 118, marginLeft: 4 },
  artWide: { maxWidth: 124, height: 132 },
  ghost: { width: '100%', height: '100%' },
  subtitle: { fontSize: 15, lineHeight: 22, maxWidth: 276 },
  card: { borderWidth: 0, borderRadius: 20, padding: 14, gap: 12 },
  cardWide: { padding: 18 },
  platformRow: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  platformCopy: { flex: 1, minWidth: 0, gap: 4 },
  nameRow: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    alignItems: 'center',
    gap: 8,
  },
  platformNote: { fontSize: 13, lineHeight: 18 },
  coverage: { gap: 2, minWidth: 0, alignSelf: 'stretch' },
  coverageText: { flexShrink: 1 },
  pill: { borderRadius: radii.full, paddingHorizontal: 9, paddingVertical: 5 },
  dropzone: {
    borderWidth: 1.5,
    borderStyle: 'dashed',
    borderColor: colors.controlBorder,
    borderRadius: radii.lg,
    backgroundColor: colors.bg,
    paddingHorizontal: 14,
    paddingVertical: 12,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  dropzoneWide: { paddingVertical: 16 },
  dropzoneIcon: {
    width: 24,
    height: 24,
    alignItems: 'center',
    justifyContent: 'center',
  },
  dropzoneText: { flex: 1, minWidth: 0, gap: 4, justifyContent: 'center' },
  focused: {
    borderStyle: 'solid',
    borderColor: colors.accentDeep,
  },
  pressed: { backgroundColor: colors.progressTrack },
  disabled: { backgroundColor: colors.inactiveSurface },
  compactCard: {
    minHeight: 64,
    borderWidth: 0,
    borderRadius: 20,
    paddingHorizontal: 14,
    paddingVertical: 10,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  moreCopy: { flex: 1, minWidth: 0 },
  scanAction: { gap: 12, paddingHorizontal: 4, paddingTop: 6 },
  privacyTitle: { flexDirection: 'row', alignItems: 'center', gap: 8 },
  consentLocked: { opacity: 0.6 },
  loading: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingVertical: 8,
  },
});
