import { LinearGradient } from 'expo-linear-gradient';
import { Image } from 'expo-image';
import { ArrowRight } from 'lucide-react-native';
import { Platform, Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { colors, radii } from '@/theme';

const webAuditReviewProps = Platform.select({
  web: { dataSet: { auditReview: '' } },
});

type GreetingProps = {
  name: string;
  onAvatarPress?: () => void;
};

export function GreetingHeader({ name, onAvatarPress }: GreetingProps) {
  return (
    <View style={styles.greeting}>
      <AppText
        accessibilityRole="header"
        variant="title"
        style={styles.greetingCopy}>
        hey, {name} 👋
      </AppText>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Open profile"
        onPress={onAvatarPress}
        style={({ pressed }) => [
          styles.profileButton,
          pressed && styles.pressed,
        ]}>
        <GhostAvatar size={40} />
      </Pressable>
    </View>
  );
}

/** The account's avatar: the Ghostpost mark in a lavender medallion. */
export function GhostAvatar({ size }: { size: number }) {
  const mark = Math.round(size * 0.7);

  return (
    <LinearGradient
      colors={[...colors.avatarGradient]}
      style={[
        styles.avatar,
        { width: size, height: size, borderRadius: size / 2 },
      ]}>
      <Image
        source={require('@/assets/images/logo-trim.png')}
        style={{ width: mark, height: mark }}
        contentFit="contain"
      />
    </LinearGradient>
  );
}

type AuditProps = {
  headline: string;
  onReview?: () => void;
};

export function AuditBanner({ headline, onReview }: AuditProps) {
  return (
    <LinearGradient colors={[...colors.auditGradient]} style={styles.banner}>
      <AppText
        variant="caption"
        color={colors.white}
        weight="600"
        style={styles.auditLabel}>
        your ghost audit
      </AppText>
      <View style={styles.bannerBody}>
        <AppText
          variant="headline"
          color={colors.white}
          style={styles.headline}>
          {headline}
        </AppText>
        <Image
          source={require('@/assets/images/logo-transparent.png')}
          style={styles.bannerGhost}
          contentFit="contain"
        />
      </View>
      {onReview ? (
        <Pressable
          {...webAuditReviewProps}
          accessibilityRole="button"
          onPress={onReview}
          style={({ pressed }) => [
            styles.reviewBtn,
            pressed && styles.pressed,
          ]}>
          <AppText
            variant="bodyRegular"
            color={colors.white}
            weight="600"
            style={{ fontSize: 14 }}>
            Review posts
          </AppText>
          <ArrowRight size={16} strokeWidth={2.4} color={colors.white} />
        </Pressable>
      ) : null}
    </LinearGradient>
  );
}

const styles = StyleSheet.create({
  greeting: {
    minHeight: 46,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    paddingHorizontal: 2,
  },
  greetingCopy: { flex: 1, minWidth: 0 },
  profileButton: {
    width: 44,
    height: 44,
    flexShrink: 0,
    borderRadius: radii.full,
    alignItems: 'center',
    justifyContent: 'center',
  },
  pressed: { opacity: 0.88 },
  avatar: {
    alignItems: 'center',
    justifyContent: 'center',
    overflow: 'hidden',
  },
  banner: {
    minHeight: 208,
    borderRadius: radii['3xl'],
    padding: 18,
    overflow: 'hidden',
  },
  auditLabel: {
    marginBottom: 8,
  },
  bannerBody: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: 8,
    marginBottom: 4,
  },
  headline: {
    flex: 1,
    minWidth: 0,
    maxWidth: 254,
    lineHeight: 26,
  },
  bannerGhost: {
    width: '36%',
    maxWidth: 92,
    flexShrink: 0,
    height: 100,
  },
  reviewBtn: {
    marginTop: 'auto',
    alignSelf: 'flex-start',
    minHeight: 44,
    paddingHorizontal: 18,
    paddingVertical: 6,
    borderRadius: radii.full,
    backgroundColor: '#292135',
    flexDirection: 'row',
    gap: 8,
    alignItems: 'center',
    justifyContent: 'center',
  },
});
