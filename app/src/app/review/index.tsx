import { router } from 'expo-router';
import { ArrowRight } from 'lucide-react-native';
import { useMemo, useRef, useState } from 'react';
import { FlatList, StyleSheet, View, useWindowDimensions } from 'react-native';

import {
  AppText,
  Button,
  FilterChip,
  FlaggedPostCard,
  NavHeader,
  Screen,
} from '@/components';
import { FlaggedPostSkeleton } from '@/components/FlaggedContent';
import { InlineError } from '@/components/primitives/InlineError';
import { webScrollProps } from '@/components/primitives/mobileWeb';
import { postCheckProgress } from '@/domain/plan';
import { useReviewQuery } from '@/features/hooks';
import { colors, layout } from '@/theme';
import type { FlaggedPost, RiskLevel } from '@/domain/types';

type FilterKey = 'all' | RiskLevel;

const FILTER_INSET = 12;
const FILTER_GAP = 8;
const LOADING_ROWS = [0, 1, 2, 3] as const;

export default function ReviewScreen() {
  const [filter, setFilter] = useState<FilterKey>('all');
  const review = useReviewQuery(filter);
  const totals = review.data?.pages[0]?.filters;
  const list = useRef<FlatList<FlaggedPost>>(null);
  const { width, fontScale } = useWindowDimensions();

  const filterWidth =
    Math.min(width, layout.maxContentWidth) - 2 * FILTER_INSET;

  const usableWidth = filterWidth / fontScale;
  const columns = usableWidth >= 410 ? 4 : usableWidth >= 210 ? 2 : 1;
  const chipWidth = (filterWidth - (columns - 1) * FILTER_GAP) / columns;

  const filters = useMemo(
    () =>
      [
        { key: 'all' as const, label: 'all', count: totals?.all },
        { key: 'high' as const, label: 'high', count: totals?.high },
        { key: 'medium' as const, label: 'medium', count: totals?.medium },
        { key: 'low' as const, label: 'low', count: totals?.low },
      ] as const,
    [totals],
  );

  const posts = useMemo(
    () => review.data?.pages.flatMap((page) => page.posts) ?? [],
    [review.data],
  );

  const firstPage = review.data?.pages[0];
  const ranking = firstPage?.ranking;

  const partialLabel = postCheckProgress(
    firstPage?.scannedPostCount,
    firstPage?.totalEligiblePostCount,
  );

  return (
    <Screen tone="tint" padded={false} edges={['top', 'bottom']}>
      <View style={styles.header}>
        <NavHeader
          title="review flagged content"
          count={totals?.all}
          onBack={() =>
            router.canGoBack() ? router.back() : router.replace('/(tabs)')
          }
        />
      </View>

      <View style={styles.filters}>
        {filters.map((item) => (
          <FilterChip
            key={item.key}
            label={item.label}
            count={item.count}
            risk={item.key}
            active={filter === item.key}
            style={{ width: chipWidth }}
            onPress={() => {
              if (item.key !== filter) {
                list.current?.scrollToOffset({ offset: 0, animated: false });
                setFilter(item.key);
              }
            }}
          />
        ))}
      </View>
      {partialLabel ? (
        <AppText
          variant="label"
          color={colors.muted}
          style={styles.rankingNote}>
          {partialLabel}
        </AppText>
      ) : null}
      {ranking ? (
        <AppText
          variant="label"
          color={colors.muted}
          style={styles.rankingNote}>
          Sorted by risk, then your concerns and what’s coming up.
        </AppText>
      ) : null}

      {review.isPending ? (
        <View
          accessibilityRole="progressbar"
          accessibilityLabel="Loading flagged posts"
          style={styles.skeletons}>
          {LOADING_ROWS.map((slot) => (
            <FlaggedPostSkeleton key={slot} />
          ))}
        </View>
      ) : review.isError && !review.data ? (
        <View style={styles.center}>
          <AppText color={colors.riskHighText}>
            Could not load flagged posts.
          </AppText>
          <Button label="Try again" onPress={() => void review.refetch()} />
        </View>
      ) : (
        <FlatList
          {...webScrollProps}
          ref={list}
          data={posts}
          keyExtractor={(item) => item.id}
          contentContainerStyle={styles.list}
          ItemSeparatorComponent={() => <View style={{ height: 10 }} />}
          ListEmptyComponent={
            <AppText color={colors.muted} align="center">
              {partialLabel
                ? `No flagged posts in this filter — ${partialLabel}.`
                : 'No flagged posts in this filter.'}
            </AppText>
          }
          renderItem={({ item }) => (
            <FlaggedPostCard
              post={item}
              onPress={
                review.isPlaceholderData
                  ? undefined
                  : () => router.push(`/review/${item.id}`)
              }
            />
          )}
        />
      )}

      <View style={styles.footer}>
        <View>
          <InlineError
            message={
              review.isFetchNextPageError ? 'Could not load more posts.' : null
            }
          />
          {review.hasNextPage ? (
            <Button
              label="Load more posts"
              variant="dark"
              loading={review.isFetchingNextPage}
              disabled={review.isFetching || review.isPlaceholderData}
              onPress={() => void review.fetchNextPage()}
            />
          ) : (
            <View style={styles.paginationStatus}>
              {posts.length > 0 ? (
                <AppText variant="caption" color={colors.muted} align="center">
                  All posts loaded
                </AppText>
              ) : null}
            </View>
          )}
        </View>
        <Button
          label="Review first post"
          icon={ArrowRight}
          onPress={() => {
            if (posts[0]) router.push(`/review/${posts[0].id}`);
          }}
          disabled={posts.length === 0}
          loading={review.isPlaceholderData}
          variant={posts.length === 0 ? 'disabled' : 'primary'}
        />
      </View>
    </Screen>
  );
}

const styles = StyleSheet.create({
  header: {
    paddingHorizontal: 12,
  },
  filters: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: FILTER_GAP,
    paddingHorizontal: FILTER_INSET,
    paddingBottom: 8,
    paddingTop: 2,
  },
  rankingNote: {
    paddingHorizontal: 18,
    paddingBottom: 6,
  },
  list: {
    paddingHorizontal: 12,
    paddingBottom: 12,
    flexGrow: 1,
  },
  footer: {
    paddingHorizontal: 16,
    paddingBottom: 12,
    paddingTop: 10,
    gap: 8,
  },
  paginationStatus: {
    minHeight: layout.darkButtonHeight,
    justifyContent: 'center',
  },
  skeletons: { flex: 1, gap: 10, overflow: 'hidden', paddingHorizontal: 12 },
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
    padding: 12,
    gap: 8,
  },
});
