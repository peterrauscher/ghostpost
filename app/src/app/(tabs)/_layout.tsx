import { Tabs } from 'expo-router/js-tabs';
import { useRouter } from 'expo-router';
import { Platform, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { BottomTabBar, type TabKey } from '@/components/Chrome';
import { useNotifications } from '@/features/notifications';
import { colors } from '@/theme';

const tabRoutes = {
  home: '/(tabs)',
  scan: '/(tabs)/scan',
  notifications: '/(tabs)/notifications',
  profile: '/(tabs)/profile',
} as const;

const webTabBarProps = Platform.select({
  web: { dataSet: { safeArea: 'tabs', safeBottom: '' } },
});

export default function TabsLayout() {
  const insets = useSafeAreaInsets();
  const router = useRouter();
  const { unread } = useNotifications();

  return (
    <Tabs
      tabBar={({ state }) => {
        const routeName = state.routes[state.index]?.name;

        const active: TabKey =
          routeName === 'scan' ||
          routeName === 'notifications' ||
          routeName === 'profile'
            ? routeName
            : 'home';

        return (
          <View
            {...webTabBarProps}
            style={{
              paddingBottom: webTabBarProps
                ? undefined
                : Math.max(insets.bottom - 8, 0),
              backgroundColor: colors.surface,
              borderTopWidth: 1,
              borderTopColor: colors.border,
            }}>
            <BottomTabBar
              active={active}
              // The open feed shows its own unread dots.
              badges={{
                notifications: active === 'notifications' ? 0 : unread.length,
              }}
              onPress={(key) => router.navigate(tabRoutes[key])}
            />
          </View>
        );
      }}
      screenOptions={{ headerShown: false, animation: 'none' }}>
      <Tabs.Screen name="index" options={{ title: 'Home' }} />
      <Tabs.Screen name="scan" options={{ title: 'Scan' }} />
      <Tabs.Screen name="notifications" options={{ title: 'Updates' }} />
      <Tabs.Screen name="profile" options={{ title: 'Profile' }} />
    </Tabs>
  );
}
