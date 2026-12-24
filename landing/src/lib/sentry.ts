import { browserApiErrorsIntegration, globalHandlersIntegration, init } from '@sentry/browser';
import { PUBLIC_SENTRY_DSN } from 'astro:env/client';
import { sentryOptions } from './sentry-options';

export function initBrowserSentry(): void {
  if (!import.meta.env.PROD || !PUBLIC_SENTRY_DSN) return;

  init({
    ...sentryOptions,
    dsn: PUBLIC_SENTRY_DSN,
    integrations: [globalHandlersIntegration(), browserApiErrorsIntegration()],
    transportOptions: { fetchOptions: { referrerPolicy: 'no-referrer' } },
  });
}
