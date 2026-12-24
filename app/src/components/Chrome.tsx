import {
  Archive,
  Bell,
  Check,
  House,
  SquarePlus,
  Trash2,
  UserRound,
  type LucideIcon,
} from 'lucide-react-native';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/primitives/AppText';
import { SurfaceCard } from '@/components/primitives/SurfaceCard';
import { colors, layout, radii } from '@/theme';

export type TabKey = 'home' | 'scan' | 'notifications' | 'profile';

const tabs: { key: TabKey; label: string; Icon: LucideIcon }[] = [
  { key: 'home', label: 'home', Icon: House },
  { key: 'scan', label: 'scan', Icon: SquarePlus },
  { key: 'notifications', label: 'updates', Icon: Bell },
  { key: 'profile', label: 'profile', Icon: UserRound },
];

type TabBarProps = {
  active: TabKey;
  onPress: (key: TabKey) => void;
  dimmed?: boolean;
  /** Unread counts shown as a badge on the tab's icon. */
  badges?: Partial<Record<TabKey, number>>;
};

export function BottomTabBar({
  active,
  onPress,
  dimmed = false,
  badges,
}: TabBarProps) {
  return (
    <View
      accessibilityRole="tablist"
      style={[styles.tabBar, dimmed && { opacity: 0.62 }]}>
      {tabs.map(({ key, label, Icon }) => {
        const selected = active === key;
        const color = selected ? colors.accentDeep : colors.muted;
        const count = badges?.[key] ?? 0;

        return (
          <Pressable
            key={key}
            accessibilityRole="tab"
            accessibilityLabel={count ? `${label}, ${count} new` : label}
            accessibilityState={{ selected }}
            onPress={() => onPress(key)}
            style={({ pressed }) => [
              styles.tabItem,
              selected && styles.tabSelected,
              pressed && styles.pressed,
            ]}>
            <View>
              <Icon
                size={22}
                color={color}
                strokeWidth={selected ? 2.3 : 1.8}
              />
              {count ? (
                <View style={styles.badge}>
                  <AppText variant="micro" color={colors.white} weight="700">
                    {count > 9 ? '9+' : count}
                  </AppText>
                </View>
              ) : null}
            </View>
            <AppText
              variant="label"
              color={color}
              weight={selected ? '700' : '600'}>
              {label}
            </AppText>
          </Pressable>
        );
      })}
    </View>
  );
}

type ActionProps = {
  title: string;
  subtitle: string;
  tone?: 'danger' | 'accent' | 'success';
  disabled?: boolean;
  onPress?: () => void;
};

const toneMap = {
  danger: {
    icon: Trash2,
    color: colors.riskHighText,
    bg: colors.riskHighBg,
    title: colors.riskHighText,
  },
  accent: {
    icon: Archive,
    color: colors.accent,
    bg: colors.accentSoft,
    title: colors.fg,
  },
  success: {
    icon: Check,
    color: colors.riskLowText,
    bg: colors.riskLowBg,
    title: colors.fg,
  },
} as const;

export function ActionRow({
  title,
  subtitle,
  tone = 'accent',
  disabled = false,
  onPress,
}: ActionProps) {
  const meta = toneMap[tone];
  const Icon = meta.icon;

  return (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      disabled={disabled}
      style={({ pressed }) => [
        styles.actionControl,
        pressed && styles.pressed,
      ]}>
      <SurfaceCard elevated={false} style={styles.action}>
        <View style={[styles.iconWell, { backgroundColor: meta.bg }]}>
          <Icon size={18} color={meta.color} />
        </View>
        <View style={styles.actionCopy}>
          <AppText
            variant="bodyRegular"
            color={meta.title}
            weight="600"
            style={{ fontSize: 14 }}>
            {title}
          </AppText>
          <AppText variant="caption" color={colors.muted} weight="400">
            {subtitle}
          </AppText>
        </View>
      </SurfaceCard>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  tabBar: {
    height: layout.tabBarHeight - 1,
    alignSelf: 'center',
    width: '100%',
    maxWidth: layout.maxContentWidth,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-around',
    paddingTop: 6,
    paddingBottom: 10,
    paddingHorizontal: 8,
  },
  tabItem: {
    flex: 1,
    maxWidth: 88,
    height: 46,
    borderRadius: radii.lg,
    alignItems: 'center',
    justifyContent: 'center',
    gap: 2,
  },
  tabSelected: { backgroundColor: colors.accentSoft },
  badge: {
    position: 'absolute',
    top: -5,
    right: -9,
    minWidth: 17,
    height: 17,
    borderRadius: 9,
    paddingHorizontal: 4,
    alignItems: 'center',
    justifyContent: 'center',
    backgroundColor: colors.riskHighText,
    borderWidth: 1.5,
    borderColor: colors.surface,
  },
  pressed: { opacity: 0.88 },
  actionControl: { borderRadius: radii['2xl'] },
  action: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
    minHeight: 60,
    padding: 12,
  },
  iconWell: {
    width: 36,
    height: 36,
    flexShrink: 0,
    borderRadius: 10,
    alignItems: 'center',
    justifyContent: 'center',
  },
  actionCopy: {
    gap: 2,
    flex: 1,
    minWidth: 0,
  },
});
