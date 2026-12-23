import { Image } from 'expo-image';
import { router, useLocalSearchParams } from 'expo-router';
import { useEffect } from 'react';
import { StyleSheet, View } from 'react-native';
import { AppText, Button, Screen } from '@/components';
import { ScanProgressFill } from '@/components/primitives/ScanProgressFill';
import { useScanStatusQuery } from '@/features/hooks';
import { useLifecycle } from '@/providers/lifecycle-provider';
import { colors, radii } from '@/theme';

export default function ScanScreen() {
  const params = useLocalSearchParams<{ scanId?: string | string[] }>();

  const scanId = Array.isArray(params.scanId)
    ? params.scanId[0]
    : params.scanId;

  const scan = useScanStatusQuery(scanId);
  const lifecycle = useLifecycle();
  const data = scan.data;
  useEffect(() => {
    if (data?.status === 'succeeded')
      void lifecycle.refetch().then(() => router.replace('/'));
  }, [data?.status, lifecycle]);

  const terminalFailure =
    data?.status === 'failed' || data?.status === 'cancelled';

  const progress = data?.progress ?? 0;
  const percent = Math.round(progress * 100);

  return (
    <Screen tone="welcome">
      <View style={styles.content}>
        <Image
          source={require('@/assets/images/logo-trim.png')}
          style={styles.mascot}
          contentFit="contain"
        />
        <AppText
          accessibilityRole="header"
          variant="headline"
          color={colors.accentDeep}
          align="center"
          style={styles.message}>
          {terminalFailure ? 'scan stopped' : (data?.message ?? 'connecting…')}
        </AppText>
        <View style={styles.progress}>
          <View
            style={styles.track}
            accessibilityRole="progressbar"
            accessibilityLabel="Scan progress"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={percent}>
            <ScanProgressFill
              style={styles.fill}
              offset={`${(progress - 1) * 100}%`}
            />
          </View>
          <AppText
            aria-hidden
            variant="caption"
            color={colors.muted}
            style={styles.percent}>
            {percent}%
          </AppText>
        </View>
        {terminalFailure ? (
          <>
            <AppText variant="bodyRegular" color={colors.muted} align="center">
              Your scan did not complete. No results were opened. You can retry
              from the archive screen.
            </AppText>
            <Button
              label="back to archives"
              onPress={() => router.replace('/(tabs)/scan')}
            />
          </>
        ) : null}
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  content: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
    gap: 24,
    paddingHorizontal: 28,
  },
  mascot: { width: 88, height: 120 },
  message: { alignSelf: 'stretch' },
  progress: { width: '100%', maxWidth: 200, gap: 6 },
  percent: { textAlign: 'center', fontVariant: ['tabular-nums'] },
  track: {
    height: 6,
    borderRadius: radii.full,
    backgroundColor: colors.progressTrack,
    overflow: 'hidden',
  },
  fill: {
    width: '100%',
    height: '100%',
    borderRadius: radii.full,
    backgroundColor: colors.accent,
  },
});
