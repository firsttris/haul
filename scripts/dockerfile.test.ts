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
