/// <reference types="jest" />

import { scrubSentryEvent } from './sentry-scrub';

it('keeps symbolication data without sending contact details, signed URLs or review IDs', () => {
  const privateText = 'sensitive@example.net';
  const name = 'entry-d20647de575e51ffb34fb8a517063ae7.js';
  const bundle = `https://app.example.net/_expo/static/js/web/${name}?signature=${privateText}`;
  const debugId = '9c90328e-48f0-4fdf-a930-6bfb791e4d6b';

  const event = {
    request: { url: bundle, headers: { authorization: privateText } },
    user: { email: privateText },
    breadcrumbs: [{ message: privateText }],
    extra: { archive: privateText },
    exception: {
      values: [
        {
          type: 'TypeError',
          value: privateText,
          stacktrace: {
            frames: [
              { filename: `https://app.example.net/review/${privateText}` },
              {
                filename: `app:///${name}`,
                lineno: 4,
                colno: 28,
                vars: { text: privateText },
              },
            ],
          },
        },
        { type: privateText, value: privateText },
      ],
    },
    debug_meta: {
      images: [{ type: 'sourcemap', code_file: bundle, debug_id: debugId }],
    },
  };

  const result = scrubSentryEvent(event);
  const file = `app:///_expo/static/js/web/${name}`;

  expect(result?.exception.values[0]).toMatchObject({
    type: 'TypeError',
    stacktrace: { frames: [{}, { filename: file, lineno: 4, colno: 28 }] },
  });
  expect(result?.debug_meta?.images[0]).toMatchObject({
    code_file: file,
    debug_id: debugId,
  });
  expect(JSON.stringify(result)).not.toMatch(
    /sensitive|signature|review|example\.net/,
  );
});

it('drops free-form messages instead of forwarding them as errors', () => {
  const message = { level: 'error', message: 'raw archive text' };

  expect(scrubSentryEvent(message)).toBeNull();
});
