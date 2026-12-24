// Install native upload build steps only on builds with Sentry credentials.
module.exports = ({ config }) => {
  const organization = process.env.SENTRY_ORG;

  if (
    organization &&
    process.env.SENTRY_AUTH_TOKEN &&
    process.env.EXPO_PUBLIC_SENTRY_DSN
  ) {
    config.plugins.push([
      '@sentry/react-native/expo',
      { organization, project: 'ghostpost-app' },
    ]);
  }

  return config;
};
