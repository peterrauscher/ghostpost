// The app and landing site install different Sentry SDKs independently. Only
// describe the fields we consume so neither build needs the other's packages.
interface Frame {
  filename?: string;
  lineno?: number;
  colno?: number;
  in_app?: boolean;
}

interface Exception {
  type?: string;
  mechanism?: { handled?: boolean };
  stacktrace?: { frames?: Frame[] };
}

interface DebugImage {
  type: string;
  debug_id: string;
  code_file?: string;
}

interface ErrorReport {
  event_id?: string;
  timestamp?: number;
  environment?: string;
  release?: string;
  level?: string;
  exception?: { values?: Exception[] };
  debug_meta?: { images?: DebugImage[] };
}

// Only keep build assets. Even a query-free page URL can contain a review ID.
const asset =
  /(?:^|\/)((?:_expo\/static\/js\/web|_astro)\/[\w.-]+\.js|main\.jsbundle|index\.(?:ios|android)\.bundle|(?:index|worker)\.js)$/;

const errorType =
  /^(?:Type|Range|Reference|Syntax|URI|Eval|Aggregate|Network|Abort|Timeout)?Error$/;

function assetPath(url?: string) {
  const path = url?.split(/[?#]/, 1)[0];

  // React Native's RewriteFrames strips the Expo directory on web.
  if (path && /^app:\/\/\/entry-[a-f0-9]{32}\.js$/.test(path)) {
    return path.replace('app:///', 'app:///_expo/static/js/web/');
  }

  const file = path && asset.exec(path)?.[1];

  return file ? `app:///${file}` : undefined;
}

function scrubException(exception: Exception) {
  const type =
    exception.type && errorType.test(exception.type) ? exception.type : 'Error';

  const frames = exception.stacktrace?.frames?.map(
    ({ filename, lineno, colno, in_app }) => ({
      filename: assetPath(filename),
      lineno,
      colno,
      in_app,
    }),
  );

  return {
    type,
    value: type,
    mechanism: { type: 'generic', handled: exception.mechanism?.handled },
    stacktrace: frames?.length ? { frames } : undefined,
  };
}

// Construct a new event rather than trying to redact every field an SDK adds.
export function scrubSentryEvent(event: ErrorReport) {
  if (!event.exception?.values?.length) return null;

  const images: { type: 'sourcemap'; code_file: string; debug_id: string }[] =
    [];

  const level: 'fatal' | 'error' = event.level === 'fatal' ? 'fatal' : 'error';

  for (const image of event.debug_meta?.images ?? []) {
    if (image.type !== 'sourcemap') continue;

    const file = assetPath(image.code_file);

    if (file && /^[0-9a-f-]{36}$/i.test(image.debug_id)) {
      images.push({
        type: 'sourcemap',
        code_file: file,
        debug_id: image.debug_id,
      });
    }
  }

  return {
    type: undefined,
    event_id: event.event_id,
    timestamp: event.timestamp,
    environment: event.environment,
    release: event.release,
    platform: 'javascript',
    level,
    exception: { values: event.exception.values.map(scrubException) },
    debug_meta: images.length ? { images } : undefined,
  };
}
