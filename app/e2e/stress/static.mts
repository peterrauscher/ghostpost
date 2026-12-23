import { execFile } from 'node:child_process';
import { createReadStream } from 'node:fs';
import { stat } from 'node:fs/promises';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, resolve, sep } from 'node:path';
import { promisify } from 'node:util';

const execute = promisify(execFile);

const contentTypes = new Map([
  ['.html', 'text/html; charset=utf-8'],
  ['.js', 'text/javascript; charset=utf-8'],
  ['.css', 'text/css; charset=utf-8'],
  ['.json', 'application/json'],
  ['.png', 'image/png'],
  ['.jpg', 'image/jpeg'],
  ['.jpeg', 'image/jpeg'],
  ['.svg', 'image/svg+xml'],
  ['.webp', 'image/webp'],
  ['.ico', 'image/x-icon'],
  ['.ttf', 'font/ttf'],
  ['.woff2', 'font/woff2'],
]);

export async function serveExport(
  directory: string,
  apiOrigin: string,
  reuse = false,
) {
  const root = resolve(directory);

  if (reuse) {
    await stat(resolve(root, 'index.html'));
  } else {
    console.log(`Exporting Expo web to ${directory}`);
    await execute(
      'npx',
      [
        '--no-install',
        'expo',
        'export',
        '--platform',
        'web',
        '--output-dir',
        root,
      ],
      {
        env: { ...process.env, EXPO_PUBLIC_API_URL: apiOrigin },
        maxBuffer: 4 * 1024 * 1024,
      },
    );
  }

  const server = createServer(async (request, response) => {
    const pathname = new URL(request.url ?? '/', 'http://localhost').pathname;
    let path: string;

    try {
      path = resolve(root, `.${decodeURIComponent(pathname)}`);
    } catch {
      response.writeHead(400).end();

      return;
    }

    if (path !== root && !path.startsWith(`${root}${sep}`)) {
      response.writeHead(404).end();

      return;
    }

    const candidates = [path, `${path}.html`, resolve(path, 'index.html')];

    if (pathname.startsWith('/review/'))
      candidates.push(resolve(root, 'review/[id].html'));

    if (!extname(pathname))
      candidates.push(
        resolve(root, '+not-found.html'),
        resolve(root, '404.html'),
      );

    for (const file of candidates) {
      const info = await stat(file).catch(() => null);

      if (!info?.isFile()) continue;

      const status =
        file.endsWith(`${sep}+not-found.html`) ||
        file.endsWith(`${sep}404.html`)
          ? 404
          : 200;

      response.writeHead(status, {
        'content-type':
          contentTypes.get(extname(file)) ?? 'application/octet-stream',
        'content-length': info.size,
      });

      if (request.method === 'HEAD') response.end();
      else
        createReadStream(file)
          .on('error', () => response.destroy())
          .pipe(response);

      return;
    }

    response.writeHead(404).end();
  });

  await new Promise<void>((ready, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', ready);
  });

  // SAFETY: the awaited listen call binds an IP address, not a Unix socket.
  const { port } = server.address() as AddressInfo;

  return {
    origin: `http://127.0.0.1:${port}`,
    close: () => new Promise<void>((done) => server.close(() => done())),
  };
}
