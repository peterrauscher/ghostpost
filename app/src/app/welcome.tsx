import { Image } from 'expo-image';
import { router } from 'expo-router';
import { useRef, useState } from 'react';
import {
  NativeScrollEvent,
  NativeSyntheticEvent,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  useWindowDimensions,
  View,
} from 'react-native';

import { Button, CarouselDots, Screen, AppText } from '@/components';
import { colors, layout } from '@/theme';

const webPagerProps = Platform.select({
  web: { dataSet: { appScroll: 'pager' } },
});

const webSlideProps = Platform.select({
  web: { dataSet: { appScroll: 'slide' } },
});

const webSnapProps = Platform.select({
  web: { dataSet: { appSnap: '' } },
});

const styles = StyleSheet.create({
  pager: {
    flex: 1,
  },
  pagerContent: { width: '100%' },
  webSnap: { width: '100%', flexShrink: 0 },
  slide: {
    flexGrow: 1,
    alignItems: 'center',
    justifyContent: 'center',
    paddingHorizontal: 26,
    paddingVertical: 12,
    gap: 8,
  },
  orbit: {
    width: '100%',
    maxWidth: 308,
    aspectRatio: 308 / 264,
    alignItems: 'center',
    justifyContent: 'center',
  },
  mascot: {
    width: '80%',
    height: '100%',
  },
  orbitIcon: {
    position: 'absolute',
    width: '15%',
    aspectRatio: 1,
  },
  ig: {
    left: '4%',
    top: '6%',
    transform: [{ rotate: '21deg' }],
  },
  tt: {
    right: '3%',
    top: '3%',
    transform: [{ rotate: '-17deg' }],
  },
  x: {
    right: '3%',
    bottom: '8%',
    transform: [{ rotate: '9deg' }],
  },
  fb: {
    left: '5%',
    bottom: '6%',
    transform: [{ rotate: '-13deg' }],
  },
  reddit: {
    left: '1%',
    top: '46%',
    transform: [{ rotate: '5deg' }],
  },
  connectArt: { width: 160, maxWidth: '100%', aspectRatio: 1 },
  wipeArt: { width: 200, maxWidth: '100%', aspectRatio: 200 / 168 },
  headline: { alignItems: 'center' },
  body: { maxWidth: 286, fontSize: 15, lineHeight: 21 },
  footer: {
    paddingHorizontal: 28,
    paddingBottom: 12,
    paddingTop: 4,
    gap: 4,
  },
  loginRow: {
    minHeight: 44,
    flexDirection: 'row',
    flexWrap: 'wrap',
    justifyContent: 'center',
    alignItems: 'center',
    gap: 3,
  },
  pressed: { opacity: 0.88 },
});

type Slide = {
  key: 'brand' | 'connect' | 'review';
  titleLines: readonly { text: string; color: string }[];
  body: string;
};

const SLIDE_COPY = [
  {
    key: 'brand',
    titleLines: [
      { text: "let's clean", color: colors.fg },
      { text: 'your slate', color: colors.accentDeep },
    ] as const,
    body: 'Upload an X or Reddit export. Ghostpost flags posts you may want to review.',
  },
  {
    key: 'connect',
    titleLines: [
      { text: 'upload your archives,', color: colors.fg },
      { text: 'we’ll scan them.', color: colors.accentDeep },
    ] as const,
    body: 'Use a ZIP export from X or Reddit. You don’t need to connect your account.',
  },
  {
    key: 'review',
    titleLines: [
      { text: 'review your', color: colors.fg },
      { text: 'flagged posts', color: colors.accentDeep },
    ] as const,
    body: 'Keep, archive, or delete posts in your Ghostpost copy. Your live posts stay unchanged.',
  },
] as const satisfies readonly Slide[];

function BrandArt() {
  return (
    <View style={styles.orbit}>
      <Image
        source={require('@/assets/images/logo-transparent.png')}
        style={styles.mascot}
        contentFit="contain"
      />
      <Image
        source={require('@/assets/icons/instagram-trim.png')}
        style={[styles.orbitIcon, styles.ig]}
        contentFit="contain"
      />
      <Image
        source={require('@/assets/icons/tiktok-trim.png')}
        style={[styles.orbitIcon, styles.tt]}
        contentFit="contain"
      />
      <Image
        source={require('@/assets/icons/x-trim.png')}
        style={[styles.orbitIcon, styles.x]}
        contentFit="contain"
      />
      <Image
        source={require('@/assets/icons/facebook-trim.png')}
        style={[styles.orbitIcon, styles.fb]}
        contentFit="contain"
      />
      <Image
        source={require('@/assets/icons/reddit-trim.png')}
        style={[styles.orbitIcon, styles.reddit]}
        contentFit="contain"
      />
    </View>
  );
}

function ConnectArt() {
  return (
    <Image
      source={require('@/assets/images/ghosts/connect-ghost-suit.png')}
      style={styles.connectArt}
      contentFit="contain"
    />
  );
}

function ReviewArt() {
  return (
    <Image
      source={require('@/assets/images/ghosts/review-wipe-ghost.png')}
      style={styles.wipeArt}
      contentFit="contain"
    />
  );
}

function SlideArt({
  slideKey,
}: {
  slideKey: (typeof SLIDE_COPY)[number]['key'];
}) {
  if (slideKey === 'brand') return <BrandArt />;

  if (slideKey === 'connect') return <ConnectArt />;

  return <ReviewArt />;
}

export default function WelcomeScreen() {
  const { width } = useWindowDimensions();
  const slideWidth = Math.min(width, layout.maxContentWidth);
  const [index, setIndex] = useState(0);
  const pager = useRef<ScrollView>(null);
  const pagerWidth = useRef(slideWidth);

  const onScroll = (e: NativeSyntheticEvent<NativeScrollEvent>) => {
    const { contentOffset, layoutMeasurement } = e.nativeEvent;
    const pageWidth = webPagerProps ? layoutMeasurement.width : slideWidth;

    const next = Math.min(
      SLIDE_COPY.length - 1,
      Math.max(0, Math.round(contentOffset.x / pageWidth)),
    );

    setIndex(next);
  };

  return (
    <Screen tone="welcome" padded={false} edges={['top', 'bottom']}>
      <ScrollView
        ref={pager}
        {...webPagerProps}
        horizontal
        pagingEnabled={!webPagerProps}
        contentContainerStyle={webPagerProps ? styles.pagerContent : undefined}
        showsHorizontalScrollIndicator={false}
        onLayout={({ nativeEvent }) => {
          pagerWidth.current = nativeEvent.layout.width;
        }}
        onScroll={onScroll}
        scrollEventThrottle={16}
        style={styles.pager}>
        {SLIDE_COPY.map((slide, position) => {
          const page = (
            <ScrollView
              key={slide.key}
              aria-hidden={position !== index}
              accessibilityElementsHidden={position !== index}
              importantForAccessibility={
                position !== index ? 'no-hide-descendants' : 'auto'
              }
              {...webSlideProps}
              style={
                webSlideProps ? undefined : { width: slideWidth, flexGrow: 0 }
              }
              contentContainerStyle={styles.slide}
              nestedScrollEnabled>
              <SlideArt slideKey={slide.key} />
              <View accessibilityRole="header" style={styles.headline}>
                {slide.titleLines.map((line) => (
                  <AppText
                    key={line.text}
                    variant={'display'}
                    color={line.color}
                    align="center">
                    {line.text}
                  </AppText>
                ))}
              </View>
              <AppText
                variant="bodyRegular"
                color={colors.muted}
                align="center"
                style={styles.body}>
                {slide.body}
              </AppText>
            </ScrollView>
          );

          return webSnapProps ? (
            <View key={slide.key} {...webSnapProps} style={styles.webSnap}>
              {page}
            </View>
          ) : (
            page
          );
        })}
      </ScrollView>

      <View style={styles.footer}>
        <CarouselDots
          count={SLIDE_COPY.length}
          index={index}
          onSelect={(next) => {
            pager.current?.scrollTo({
              x: next * pagerWidth.current,
              animated: false,
            });
          }}
        />
        <Button
          label="get started"
          variant="dark"
          onPress={() => router.push('/login')}
        />
        <Pressable
          accessibilityRole="link"
          onPress={() => router.push('/login')}
          style={({ pressed }) => [styles.loginRow, pressed && styles.pressed]}>
          <AppText
            variant="caption"
            color={colors.muted}
            weight="500"
            style={{ fontSize: 13 }}>
            already have an account?
          </AppText>
          <AppText
            variant="caption"
            color={colors.accentDeep}
            weight="700"
            style={{ fontSize: 13 }}>
            log in
          </AppText>
        </Pressable>
      </View>
    </Screen>
  );
}
