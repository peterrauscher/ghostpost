import { Image } from 'expo-image';
import { router, useLocalSearchParams } from 'expo-router';
import { Check } from 'lucide-react-native';
import { StyleSheet, View } from 'react-native';

import {
  ActionRow,
  AppText,
  BackButton,
  Button,
  PlatformIcon,
  Screen,
  SurfaceCard,
} from '@/components';
import { FlaggedPostSkeleton } from '@/components/FlaggedContent';
import { InlineError } from '@/components/primitives/InlineError';
import { SkeletonBar } from '@/components/primitives/SkeletonBar';
import { formatCount, formatPostText } from '@/domain/format';
import { usePostQuery, useReviewActionMutation } from '@/features/hooks';
import { useFailureToast } from '@/features/failure-toast';
import { ApiError, isUnexpectedFailure } from '@/services/api/problem';
import { colors, riskColors } from '@/theme';
import type { ReviewAction } from '@/domain/types';

export default function FlagDetailScreen() {
  const { id } = useLocalSearchParams<{ id: string }>();
  const postQuery = usePostQuery(id);
  const actionMutation = useReviewActionMutation();
  const reportFailure = useFailureToast();
  const post = postQuery.data;

  const goBack = () => {
    if (router.canGoBack()) router.back();
    else router.replace('/review');
  };

  const apply = (action: ReviewAction) => {
    if (!id) return;
    actionMutation.mutate(
      { id, action },
      { onSuccess: goBack, onError: (cause) => reportFailure(cause) },
    );
  };

  const nav = (
    <View style={styles.nav}>
      <BackButton onPress={goBack} />
    </View>
  );

  if (postQuery.isLoading && !post) {
    return (
      <Screen tone="detail" padded={false} scroll>
        {nav}
        <View
          accessibilityRole="progressbar"
          accessibilityLabel="Loading flagged post"
          style={styles.content}>
          <View style={styles.riskHeader}>
            <View style={styles.riskCopy}>
              <SkeletonBar width={64} height={16} />
              <SkeletonBar width="85%" height={28} />
              <SkeletonBar width="96%" height={38} />
            </View>
            <SkeletonBar width={88} height={88} />
          </View>
          <FlaggedPostSkeleton />
          <SkeletonBar width="100%" height={60} />
        </View>
      </Screen>
    );
  }

  if (!post) {
    const missing =
      postQuery.error instanceof ApiError && postQuery.error.status === 404;

    return (
      <Screen tone="detail" padded={false} scroll>
        {nav}
        <View style={styles.center}>
          <AppText>
            {missing ? 'Post not found.' : 'Could not load this post.'}
          </AppText>
          {!missing ? (
            <Button
              label="Try again"
              onPress={() => void postQuery.refetch()}
            />
          ) : null}
        </View>
      </Screen>
    );
  }

  const riskLabel = `${post.risk.charAt(0).toUpperCase() + post.risk.slice(1)} Risk`;

  return (
    <Screen tone="detail" padded={false} scroll edges={['top', 'bottom']}>
      {nav}

      <View style={styles.content}>
        <View style={styles.riskHeader}>
          <View style={styles.riskCopy}>
            <AppText
              variant="caption"
              color={riskColors[post.risk].text}
              weight="700">
              {riskLabel}
            </AppText>
            <AppText accessibilityRole="header" variant="titleSm">
              Flagged post
            </AppText>
            <AppText
              variant="bodyRegular"
              color={colors.muted}
              style={{ lineHeight: 18 }}>
              {post.explanation}
            </AppText>
          </View>
          <Image
            source={require('@/assets/images/logo-trim.png')}
            style={styles.mascot}
            contentFit="contain"
          />
        </View>

        <SurfaceCard style={styles.postCard}>
          <View style={styles.platformRow}>
            <PlatformIcon platform={post.platform} size={22} />
            <AppText variant="caption" color={colors.fg} weight="600">
              {post.platformLabel}
            </AppText>
            <AppText
              variant="label"
              color={colors.muted}
              weight="400"
              style={styles.date}>
              {post.date}
            </AppText>
          </View>
          <AppText variant="bodyLg" weight="600">
            {formatPostText(post.quote)}
          </AppText>
          {post.likes !== undefined || post.comments !== undefined ? (
            <View style={styles.stats}>
              {post.likes !== undefined ? (
                <AppText variant="caption" color={colors.muted}>
                  ♡ {formatCount(post.likes)}
                </AppText>
              ) : null}
              {post.comments !== undefined ? (
                <AppText variant="caption" color={colors.muted}>
                  💬 {formatCount(post.comments)}
                </AppText>
              ) : null}
            </View>
          ) : null}
        </SurfaceCard>

        <View style={styles.section}>
          <AppText
            variant="caption"
            color={colors.fg}
            weight="700"
            style={{ fontSize: 13 }}>
            Why it’s flagged
          </AppText>
          <AppText
            variant="bodyRegular"
            color={colors.muted}
            style={{ lineHeight: 19 }}>
            {post.whyFlagged}
          </AppText>
        </View>

        <View style={styles.actions}>
          <AppText
            variant="caption"
            color={colors.fg}
            weight="700"
            style={{ fontSize: 13 }}>
            what you can do
          </AppText>
          <ActionRow
            tone="danger"
            title="Delete Ghostpost copy"
            subtitle="Remove this item from Ghostpost only"
            disabled={actionMutation.isPending}
            onPress={() => apply('delete_local')}
          />
          <ActionRow
            tone="accent"
            title="Archive in Ghostpost"
            subtitle="Hide this suggestion in Ghostpost"
            disabled={actionMutation.isPending}
            onPress={() => apply('archive')}
          />
          <ActionRow
            tone="success"
            title="Keep post"
            subtitle="Mark it reviewed. Your live post is unchanged."
            disabled={actionMutation.isPending}
            onPress={() => apply('keep')}
          />
        </View>
      </View>

      <View style={styles.footer}>
        <InlineError
          message={
            actionMutation.isError && !isUnexpectedFailure(actionMutation.error)
              ? 'Could not update this post. Try again.'
              : null
          }
        />
        <Button
          label="Mark as resolved"
          icon={Check}
          loading={actionMutation.isPending}
          onPress={() => apply('resolve')}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  nav: {
    paddingHorizontal: 12,
    height: 50,
    justifyContent: 'center',
  },
  content: {
    paddingHorizontal: 18,
    gap: 12,
    paddingBottom: 12,
  },
  riskHeader: {
    flexDirection: 'row',
    justifyContent: 'space-between',
    gap: 8,
    minHeight: 113,
  },
  riskCopy: {
    flex: 1,
    gap: 4,
    minWidth: 0,
  },
  mascot: {
    width: 88,
    height: 88,
    flexShrink: 0,
  },
  postCard: {
    gap: 8,
  },
  platformRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  date: { marginLeft: 'auto' },
  stats: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 12,
  },
  section: {
    gap: 6,
  },
  actions: {
    gap: 8,
  },
  footer: {
    gap: 8,
    paddingHorizontal: 18,
    paddingBottom: 12,
    paddingTop: 10,
  },
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
});
