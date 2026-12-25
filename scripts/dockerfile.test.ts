// What docker/Dockerfile promises to those who run the image, as far as it shows without building it.
import { expect, test } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const runtime =
  readFileSync(join(import.meta.dir, '..', 'docker/Dockerfile'), 'utf8')
    .split('\nFROM ')
    .at(-1) ?? '';

// A layer is new as soon as one before it is. yt-dlp and Deno are 85 of the 95 MB an update
// downloads, and most releases leave them alone.
test('what every release changes comes after what stays the same', () => {
  const layers = [...runtime.matchAll(/^COPY --from=(\w+)/gm)].map((m) => m[1]);
  expect(layers).toEqual(['video', 'video', 'server', 'web']);
});

/** Runs the image's health check with this HAUL_LISTEN; its exit code. */
const health = (listen: string) => {
  const command: string[] = JSON.parse(/^HEALTHCHECK .*? CMD (\[.*\])$/m.exec(runtime)?.[1] ?? '[]');
  return Bun.spawn(command, { env: { HAUL_LISTEN: listen } }).exited;
};

test('the health check asks where Haul listens', async () => {
  const healthy = Bun.serve({ hostname: '0.0.0.0', port: 0, fetch: () => Response.json({ status: 'ok' }) });
  const other = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch: () => new Response('something else') });
  expect(await health(`0.0.0.0:${healthy.port}`)).toBe(0);
  expect(await health(`127.0.0.1:${healthy.port}`)).toBe(0);
  expect(await health(`[::]:${healthy.port}`)).toBe(0);
  expect(await health(`0.0.0.0:${other.port}`)).not.toBe(0);
  await Promise.all([healthy, other].map((server) => server.stop(true)));
  expect(await health(`0.0.0.0:${healthy.port}`)).not.toBe(0);
});
