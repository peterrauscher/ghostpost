import { init } from '@sentry/react-native';
import Constants from 'expo-constants';
import { Platform } from 'react-native';
import { scrubSentryEvent } from './sentry-scrub';

const dsn = process.env.EXPO_PUBLIC_SENTRY_DSN;

// Expo also evaluates the root layout in Node while exporting static HTML.
if (dsn && !__DEV__ && (Platform.OS !== 'web' || globalThis.document)) {
  init({
    dsn,
    environment: 'production',
    release:
      process.env.EXPO_PUBLIC_SENTRY_RELEASE || Constants.expoConfig?.version,
    // Native crash envelopes bypass the JS privacy filter.
    enableNative: false,
    enableAutoSessionTracking: false,
    enableCaptureFailedRequests: false,
    sendDefaultPii: false,
    sendClientReports: false,
    maxBreadcrumbs: 0,
    transportOptions: { fetchOptions: { referrerPolicy: 'no-referrer' } },
    beforeSend: scrubSentryEvent,
  });
}
