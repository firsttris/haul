// scripts/install.sh against a folder in place of / and stand-ins for systemd and the download.
import { afterEach, expect, test } from 'bun:test';
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const roots: string[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true });
});

const program = (path: string, text: string) => writeFileSync(path, `#!/bin/sh\n${text}\n`, { mode: 0o755 });

/** What a version does once it is started: `dies` ends a moment after systemd called it active. */
type Behaviour = 'works' | 'silent' | 'crashes' | 'dies';

/** A machine without Haul, and what happens on it. `curl: false`: as if only wget were there, the real one for the question whether Haul answers;
 * `busybox`: it does not know --no-proxy. */
const machine = ({ curl = true, busybox = false } = {}) => {
  const root = mkdtempSync(join(tmpdir(), 'haul-install-'));
  roots.push(root);
  const bin = join(root, 'stand-ins');
  const release = join(root, 'release');
  const running = join(root, 'running');
  for (const dir of ['usr/local/bin', 'etc/systemd/system', 'run/systemd/system', 'var/lib']) mkdirSync(join(root, dir), { recursive: true });
  for (const dir of [bin, release]) mkdirSync(dir);
  program(join(bin, 'id'), 'echo 0');
  program(join(bin, 'chown'), '');
  program(join(bin, 'sudo'), 'exec "$@"');
  program(join(bin, 'sleep'), '');
  program(
    join(bin, 'systemctl'),
    `case "$*" in
  restart*|enable*--now*) cp "${root}/usr/local/bin/haul" "${running}" ;;
  *is-active*)
    [ -f "${running}" ] && ! grep -q crashes "${running}" || exit 3
    if grep -q dies "${running}"; then echo '# crashes' >> "${running}"; fi ;;
esac`,
  );
  program(join(bin, 'journalctl'), 'echo "web UI on …"; echo "Error: address already in use"');
  const download = `while [ "$1" != -o ] && [ "$1" != -O ]; do shift; done; cp "$RELEASE/\${last##*/}" "$2"`;
  const last = 'for last; do :; done';
  if (curl) {
    program(
      join(bin, 'curl'),
      `${last}
case "$*" in
  */api/health*)
    if [ -n "\${OTHER:-}" ]; then echo "$OTHER"; exit; fi
    grep -q works "${running}" && [ "$last" = "$ANSWERS" ] && echo '{"status":"ok"}' ;;
  *) ${download} ;;
esac`,
    );
  } else {
    const refuses = busybox ? `case "$*" in *--no-proxy*) exit 1 ;; *--help*) echo '-Y Use proxy'; exit ;; esac\n` : '';
    program(join(bin, 'wget'), `${refuses}${last}\ncase "$*" in */api/health*|*--help*) exec ${Bun.which('wget')} "$@" ;; esac\n${download}`);
  }
  const text = readFileSync(join(import.meta.dir, 'install.sh'), 'utf8');
  // Three tries instead of a minute
  const script = (curl ? text : text.replaceAll('have curl', 'false'))
    .replace('TRIES=60', 'TRIES=3')
    .replace(/(?<=[= ])\/(usr\/local|etc|var\/lib|run)\//g, `${root}/$1/`);

  const install = async (version: string, behaviour: Behaviour = 'works', env: Record<string, string> = {}) => {
    program(join(release, 'haul'), `# ${behaviour}\necho "haul ${version}"`);
    const archive = `haul-linux-${process.arch === 'arm64' ? 'aarch64' : 'x86_64'}.tar.gz`;
    Bun.spawnSync(['sh', '-c', `tar -czf ${archive} haul && sha256sum ${archive} > ${archive}.sha256`], { cwd: release });
    const run = Bun.spawn(['/bin/sh', '-s'], {
      stdin: Buffer.from(script),
      stderr: 'pipe',
      env: {
        PATH: `${bin}:${process.env.PATH}`,
        RELEASE: release,
        ANSWERS: 'http://127.0.0.1:8080/api/health',
        HAUL_NO_EXTRACTORS: '1',
        HAUL_NO_FFMPEG: '1',
        ...env,
      },
    });
    const [code, out, err] = await Promise.all([run.exited, new Response(run.stdout).text(), new Response(run.stderr).text()]);
    return { code, out, err };
  };
  const installed = (name: string) => {
    const path = join(root, 'usr/local/bin', name);
    return existsSync(path) ? Bun.spawnSync([path]).stdout.toString().trim() : undefined;
  };
  return {
    install,
    installed,
    stop: () => rmSync(running, { force: true }),
    /** Puts a line at the end of the settings, where it wins. */
    set: (line: string) => appendFileSync(join(root, 'etc/haul/haul.env'), `${line}\n`),
    /** As install.sh left it before it checked the start. */
    installedByAnOlderScript: () => rmSync(join(root, 'etc/haul/start-check')),
    /** The next installation stops after it replaced the file, before the restart. */
    breakOff: (now: boolean) => program(join(bin, 'chown'), now ? 'exit 1' : ''),
    /** Runs the command that `install` printed to go back. */
    goBack: (err: string) => {
      const command = err.split('\n').find((line) => line.includes('sudo mv'));
      const clean = Bun.stripANSI(command ?? 'exit 9');
      return Bun.spawnSync(['/bin/sh', '-c', clean], { env: { PATH: `${bin}:${process.env.PATH}` } }).exitCode;
    },
    withoutJournal: () => program(join(bin, 'journalctl'), 'exit 1'),
  };
};

const works = { code: 0, err: '' };

test('a Haul that answers is reported as running, on the port it was given', async () => {
  const { install, installed } = machine();
  const first = await install('1.0.0', 'works', { HAUL_PORT: '9000', ANSWERS: 'http://127.0.0.1:9000/api/health' });
  expect(first).toMatchObject(works);
  expect(first.out).toContain('Haul is running');
  expect(installed('haul')).toBe('haul 1.0.0');
});

for (const value of [`'0.0.0.0:9000'`, `"0.0.0.0:9000"`, ` 0.0.0.0:9000`, `0.0.0.0:9000 \t`, `0.0.0.0:9000\r`, ` "[::]:9000" \r`]) {
  test(`HAUL_LISTEN is read like systemd does: ${JSON.stringify(value)}`, async () => {
    const { install, set } = machine();
    await install('1.0.0');
    set(`HAUL_LISTEN=${value}`);
    expect(await install('1.1.0', 'works', { ANSWERS: 'http://127.0.0.1:9000/api/health' })).toMatchObject(works);
  });
}

for (const [name, options] of Object.entries({ wget: { curl: false }, 'BusyBox wget': { curl: false, busybox: true } })) {
  test(`${name} asks Haul itself, not a proxy`, async () => {
    const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch: () => Response.json({ status: 'ok' }) });
    const dead = 'http://127.0.0.1:1';
    const proxies = { http_proxy: dead, HTTP_PROXY: dead, all_proxy: dead, ALL_PROXY: dead };
    const result = await machine(options).install('1.0.0', 'works', { HAUL_PORT: String(server.port), ...proxies });
    await server.stop(true);
    expect(result).toMatchObject(works);
  });
}

test('wget asks no proxy of its settings file either', async () => {
  const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch: () => Response.json({ status: 'ok' }) });
  const dir = mkdtempSync(join(tmpdir(), 'haul-install-'));
  roots.push(dir);
  const WGETRC = join(dir, 'wgetrc');
  writeFileSync(WGETRC, 'use_proxy = on\nhttp_proxy = http://127.0.0.1:1\n');
  const result = await machine({ curl: false }).install('1.0.0', 'works', { HAUL_PORT: String(server.port), WGETRC });
  await server.stop(true);
  expect(result).toMatchObject(works);
});

test('a first start that fails is not reported as running', async () => {
  const { code, out, err } = await machine().install('1.0.0', 'crashes');
  expect(out).not.toContain('Haul is running');
  expect(err).toContain('address already in use');
  expect(err).toContain('above');
  expect(err).not.toContain('haul.old');
  expect(code).toBe(1);
});

test('without a journal nothing is said to be above', async () => {
  const { install, withoutJournal } = machine();
  withoutJournal();
  const { code, err } = await install('1.0.0', 'crashes');
  expect(err).toContain('Haul does not run');
  expect(err).not.toContain('above');
  expect(code).toBe(1);
});

for (const answer of ['{"status":"ok"}', '<html>Login</html>']) {
  test(`another service on the port does not count as Haul: ${answer}`, async () => {
    const { code, out } = await machine().install('1.0.0', 'dies', { OTHER: answer });
    expect(out).not.toContain('Haul is running');
    expect(code).toBe(1);
  });
}

test('a page of another service is not the answer of a Haul that runs', async () => {
  const { code, out } = await machine().install('1.0.0', 'silent', { OTHER: '<html>Login</html>' });
  expect(out).not.toContain('Haul is running');
  expect(code).toBe(1);
});

test('a Haul that runs but does not answer yet is left alone', async () => {
  const { install } = machine();
  await install('1.0.0');
  const { code, out, err } = await install('1.1.0', 'silent');
  expect(code).toBe(1);
  expect(out).not.toContain('Haul updated');
  expect(err).toContain('does not answer yet');
  // It may be in the middle of changing the database: no advice to go back now
  expect(err).not.toContain('haul.old');
});

test('after an update that does not start, the version before is still there', async () => {
  const { install, installed } = machine();
  await install('1.0.0');
  const update = await install('1.1.0', 'crashes');
  expect(update.code).toBe(1);
  expect(update.out).not.toContain('Haul updated');
  expect(update.err).toContain('haul.old');
  expect(installed('haul.old')).toBe('haul 1.0.0');
  await install('1.1.1', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.0.0');
  expect(await install('1.1.2')).toMatchObject(works);
  expect(installed('haul')).toBe('haul 1.1.2');
});

test('a version that worked is kept even if Haul was stopped before the update', async () => {
  const { install, installed, stop } = machine();
  await install('1.0.0');
  await install('1.1.0');
  stop();
  await install('1.2.0', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.1.0');
});

test('a version that never answered does not replace the one that worked', async () => {
  const { install, installed } = machine();
  await install('1.0.0');
  await install('1.1.0', 'silent');
  await install('1.1.0', 'silent');
  expect(installed('haul.old')).toBe('haul 1.0.0');
});

test('one that only answered after the script gave up counts as working', async () => {
  const { install, installed } = machine();
  await install('1.0.0');
  await install('1.1.0', 'works', { ANSWERS: 'later' });
  await install('1.2.0', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.1.0');
});

test('a first version that never worked is not one to go back to', async () => {
  const { install, installed } = machine();
  await install('1.0.0', 'crashes');
  const { err } = await install('1.0.1', 'crashes');
  expect(installed('haul.old')).toBeUndefined();
  expect(err).not.toContain('haul.old');
});

test('the version an older install.sh put there is kept, also when it is stopped', async () => {
  const { install, installed, installedByAnOlderScript, stop } = machine();
  await install('1.0.0');
  installedByAnOlderScript();
  stop();
  await install('1.1.0', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.0.0');
});

test('a file that was never started does not replace the version that worked', async () => {
  const { install, installed, breakOff } = machine();
  await install('1.0.0');
  breakOff(true);
  expect((await install('1.1.0')).code).toBe(1);
  breakOff(false);
  // 1.0.0 is still running and answers, but the file is 1.1.0 by now
  await install('1.2.0', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.0.0');
});

test('the version someone went back to is kept at the next update', async () => {
  const { install, installed, goBack, stop } = machine();
  await install('1.0.0');
  const { err } = await install('1.1.0', 'crashes');
  expect(goBack(err)).toBe(0);
  expect(installed('haul')).toBe('haul 1.0.0');
  stop();
  await install('1.2.0', 'crashes');
  expect(installed('haul.old')).toBe('haul 1.0.0');
});

test('a first installation that broke off before the settings is finished by the next one', async () => {
  const { install, breakOff } = machine();
  breakOff(true);
  await install('1.0.0');
  breakOff(false);
  expect(await install('1.0.0')).toMatchObject(works);
});
