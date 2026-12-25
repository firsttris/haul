// scripts/install.sh against a folder in place of / and stand-ins for systemd and the download.
import { afterEach, expect, test } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const roots: string[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true });
});

const program = (path: string, text: string) => writeFileSync(path, `#!/bin/sh\n${text}\n`, { mode: 0o755 });

/** A machine without Haul. `state` is what systemd says about the service, `answers` where Haul answers. */
const machine = () => {
  const root = mkdtempSync(join(tmpdir(), 'haul-install-'));
  roots.push(root);
  const bin = join(root, 'stand-ins');
  for (const dir of [bin, 'usr/local/bin', 'etc/systemd/system', 'run/systemd/system', 'var/lib'].map((d) => (d === bin ? d : join(root, d)))) {
    mkdirSync(dir, { recursive: true });
  }
  program(join(bin, 'id'), 'echo 0');
  program(join(bin, 'chown'), '');
  program(join(bin, 'sleep'), '');
  program(join(bin, 'systemctl'), `case "$*" in *is-active*) [ "$STATE" = active ] ;; esac`);
  program(join(bin, 'journalctl'), 'echo "Error: address already in use"');
  program(
    join(bin, 'curl'),
    `for last; do :; done
case "$*" in
  */api/health*) [ "$last" = "$ANSWERS" ] ;;
  *) while [ "$1" != -o ]; do shift; done; cp "${root}/release/\${last##*/}" "$2" ;;
esac`,
  );
  const script = readFileSync(join(import.meta.dir, 'install.sh'), 'utf8').replace(/(?<=[= ])\/(usr\/local|etc|var\/lib|run)\//g, `${root}/$1/`);
  const install = (version: string, env: Record<string, string>) => {
    const release = join(root, 'release');
    mkdirSync(release, { recursive: true });
    program(join(release, 'haul'), `echo "haul ${version}"`);
    const arch = process.arch === 'arm64' ? 'aarch64' : 'x86_64';
    const pack = `tar -czf haul-linux-${arch}.tar.gz haul && sha256sum haul-linux-${arch}.tar.gz > haul-linux-${arch}.tar.gz.sha256`;
    Bun.spawnSync(['sh', '-c', pack], { cwd: release });
    const run = Bun.spawnSync(['sh', '-s'], {
      stdin: Buffer.from(script),
      env: { PATH: `${bin}:${process.env.PATH}`, HAUL_NO_EXTRACTORS: '1', HAUL_NO_FFMPEG: '1', STATE: 'active', ...env },
    });
    return { code: run.exitCode, out: run.stdout.toString(), err: run.stderr.toString() };
  };
  const installed = (name: string) => {
    const path = join(root, 'usr/local/bin', name);
    return existsSync(path) ? Bun.spawnSync([path, '--version']).stdout.toString().trim() : undefined;
  };
  return { install, installed };
};

const ANSWERS = 'http://127.0.0.1:8080/api/health';

test('a Haul that answers is reported as running, on the port it was given', () => {
  const { install, installed } = machine();
  const first = install('1.0.0', { HAUL_PORT: '9000', ANSWERS: 'http://127.0.0.1:9000/api/health' });
  expect(first).toMatchObject({ code: 0, err: '' });
  expect(first.out).toContain('Haul is running');
  expect(installed('haul')).toBe('haul 1.0.0');
});

test('a first start that fails is not reported as running', () => {
  const { code, out, err } = machine().install('1.0.0', { STATE: 'activating' });
  expect(out).not.toContain('Haul is running');
  expect(err).toContain('address already in use');
  expect(code).toBe(1);
});

test('a Haul that runs but never answers counts as failed', () => {
  const { code, out } = machine().install('1.0.0', { ANSWERS: '' });
  expect(out).not.toContain('Haul is running');
  expect(code).toBe(1);
});

test('after an update that does not start, the version before is still there', () => {
  const { install, installed } = machine();
  install('1.0.0', { ANSWERS });
  const update = install('1.1.0', { ANSWERS: '' });
  expect(update.code).toBe(1);
  expect(update.out).not.toContain('Haul updated');
  expect(update.err).toContain('haul.old');
  expect(installed('haul.old')).toBe('haul 1.0.0');
  // Another try: the broken one does not replace it
  install('1.1.1', { STATE: 'activating' });
  expect(installed('haul.old')).toBe('haul 1.0.0');
  expect(install('1.1.2', { ANSWERS })).toMatchObject({ code: 0, err: '' });
  expect(installed('haul')).toBe('haul 1.1.2');
});
