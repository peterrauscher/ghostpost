import { scrubSentryEvent } from '../../../app/src/services/sentry-scrub';

// Both SDKs start without session, replay, tracing or breadcrumb integrations.
export const sentryOptions = {
  environment: 'production',
  defaultIntegrations: false as const,
  sendClientReports: false,
  enhanceFetchErrorMessages: false as const,
  maxBreadcrumbs: 0,
  dataCollection: {
    userInfo: false,
    cookies: false,
    httpHeaders: false,
    httpBodies: [],
    urlQueryParams: false,
    databaseQueryData: false,
    stackFrameVariables: false,
    frameContextLines: 0,
  },
  beforeSend: scrubSentryEvent,
};
