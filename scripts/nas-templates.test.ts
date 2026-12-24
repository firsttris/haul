// The templates for NAS systems (docker/{synology,truenas,unraid}, docs/nas.md) are copied by users
// as they are: they must fit the image and the documented variables.
import { expect, test } from 'bun:test';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const read = (path: string) => readFileSync(join(import.meta.dir, '..', path), 'utf8');
const IMAGE = 'tristanteu/haul:latest';
const documented = new Set([...read('docs/installation.md').matchAll(/^\| `([A-Z0-9_]+)`/gm)].map((m) => m[1]));

type Service = { image: string; container_name: string; ports: string[]; volumes: string[]; environment: string[] };
type Compose = { services: { haul: Service } };

for (const system of ['synology', 'truenas']) {
  test(`${system}: the compose file starts the published image without anything to generate`, () => {
    const text = read(`docker/${system}/compose.yml`);
    const { haul } = (Bun.YAML.parse(text) as Compose).services;
    expect(haul.image).toBe(IMAGE);
    // The setup page and the docs name the container "haul"
    expect(haul.container_name).toBe('haul');
    expect(haul.ports).toEqual(['8080:8080']);
    expect(haul.volumes.map((v) => v.split(':')[1])).toEqual(['/config', '/downloads/done']);
    // Downloads in progress are on a volume too, not inside the container
    expect(haul.environment).toEqual(['HAUL_TMP_DIR=/config/tmp']);
    expect(text).toContain(`nas.html#${system}`);
  });
}

test('unraid: the template starts the published image as nobody:users', async () => {
  const text = read('docker/unraid/haul.xml');
  const configs: Record<string, string>[] = [];
  const texts = new Map<string, string>();
  const collect = (tag: string) => ({
    text(chunk: { text: string }) {
      texts.set(tag, (texts.get(tag) ?? '') + chunk.text);
    },
  });
  await new HTMLRewriter()
    .on('Config', {
      element(el) {
        configs.push(Object.fromEntries(el.attributes));
      },
    })
    .on('Repository', collect('Repository'))
    .on('Name', collect('Name'))
    .on('ExtraParams', collect('ExtraParams'))
    .transform(new Response(text))
    .text();
  expect(texts.get('Repository')).toBe(IMAGE);
  expect(texts.get('Name')).toBe('haul');
  expect(texts.get('ExtraParams')).toContain('--user 99:100');
  const targets = (type: string) => configs.filter((c) => c.type === type).map((c) => c.target);
  expect(targets('Port')).toEqual(['8080']);
  expect(targets('Path').sort()).toEqual(['/config', '/downloads/done', '/downloads/tmp']);
  for (const name of targets('Variable')) expect(documented).toContain(name);
  // Nothing a user would have to fill in before the first start
  expect(configs.filter((c) => c.required === 'true' && !c.default)).toEqual([]);
});

// Unraid's users reach the shares as members of the group "users" (100): without write permission for
// the group they cannot move or delete what Haul (99:100) downloaded.
test('unraid: Haul runs with a umask that lets the group write', () => {
  const template = read('docker/unraid/haul.xml');
  const args = (/<PostArgs>(.*)<\/PostArgs>/.exec(template)?.[1] ?? 'haul').replaceAll('&amp;', '&');
  // Unraid appends the arguments to `docker create … <image>` in a shell; "haul" here prints its umask
  const dir = mkdtempSync(join(tmpdir(), 'haul-unraid-'));
  writeFileSync(join(dir, 'haul'), '#!/bin/sh\numask\n', { mode: 0o755 });
  const { stdout } = Bun.spawnSync(['sh', '-c', `umask 022; env ${args}`], {
    env: { PATH: `${dir}:${process.env.PATH}` },
  });
  rmSync(dir, { recursive: true });
  expect(stdout.toString().trim()).toBe('0002');
});
