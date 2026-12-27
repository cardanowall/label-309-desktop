// Try on this computer what users have to rely on: an installed app replaces itself by a newer
// version, and not by a package that somebody changed on the way.
//
//   node scripts/try-update.ts
//
// It builds two versions of the app, with keys made for this run and a server of its own in
// the place of the real ones, installs the older in a folder under `target`, and goes the way
// of a user in it. The newer one is packed, named and signed as a release does it. The app is
// driven through its `e2e` feature (`src-tauri/src/remote.rs`) and has a name and an identifier
// of its own, so an app that is installed here is not touched. On Windows the installer writes
// its entry for that name, and it is uninstalled again, with what is set for the user meanwhile.

import { execFileSync, spawn, spawnSync } from 'node:child_process';
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { basename, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';

import { privateKey } from './minisign.ts';
import { EMPTY_CHANNEL, ofVersion, PACKAGES, signedAs, type Package } from './packages.ts';

const NAME = 'CardanoWall Update Trial';
const OLD = '0.0.1';
const NEW = '0.0.2';
const PATIENCE = 60_000;

const ROOT = resolve(import.meta.dirname, '..');
const TARGET = join(ROOT, 'src-tauri/target');
const WORK = join(TARGET, 'try-update');
const CLI = join(ROOT, 'node_modules/@tauri-apps/cli/tauri.js');
const HOME = join(WORK, 'home');

const sleep = (ms: number): Promise<void> => new Promise((done) => setTimeout(done, ms));
async function until<T>(what: string, look: () => Promise<T | null> | T | null): Promise<T> {
  const begun = Date.now();
  for (;;) {
    const found = await look();
    if (found !== null) return found;
    if (Date.now() - begun > PATIENCE) throw new Error(`not until now: ${what}`);
    await sleep(100);
  }
}
const isRunning = (id: number): boolean => {
  try {
    return process.kill(id, 0);
  } catch {
    return false;
  }
};
const run = (args: readonly string[], env: NodeJS.ProcessEnv = {}): void =>
  void execFileSync(process.execPath, [CLI, ...args], {
    cwd: ROOT,
    env: { ...process.env, CARGO_TARGET_DIR: TARGET, ...env },
    stdio: 'inherit',
  });

// What the environment of the app names, so that nothing of it lands in the user's folders.
const APART = {
  CW_E2E_FOLDER: join(WORK, 'data'),
  CW_E2E_PUBLIC_SERVERS: 'http://127.0.0.1:9',
  HOME,
  CFFIXED_USER_HOME: HOME,
  XDG_CACHE_HOME: join(HOME, '.cache'),
  XDG_CONFIG_HOME: join(HOME, '.config'),
  XDG_DATA_HOME: join(HOME, '.local/share'),
  XDG_STATE_HOME: join(HOME, '.local/state'),
};

// How each system has the app: what is built, where it is installed, and what is started.
interface System {
  readonly bundle: string;
  // What a release has for it.
  readonly package: Package;
  // Turns what was built into the package that replaces an installed app.
  pack(built: string, to: string): void;
  // Installs what was built, and says what to start.
  install(built: string): string;
  // Whether there was an app that an uninstaller removes. It closes one that runs.
  uninstall(): boolean;
}

const INSTALLED = join(WORK, 'installed');
const ON_WINDOWS = join(INSTALLED, 'cardanowall-desktop.exe');
// What only the app of this run looks at, and stops without.
const FOR_THE_USER = ['CW_E2E_FOLDER', 'CW_E2E_PUBLIC_SERVERS'] as const;
const reg = (does: 'add' | 'delete', ...what: readonly string[]): void =>
  void execFileSync('reg', [does, 'HKCU\\Environment', ...what, '/f']);
// Runs an installer or an uninstaller. It takes everything after `names` as the folder, and no
// quotes around it.
function nsis(program: string, names: string): void {
  const { status, error } = spawnSync(program, ['/S', `${names}${INSTALLED}`], {
    timeout: PATIENCE,
    windowsVerbatimArguments: true,
  });
  if (status !== 0) throw error ?? new Error(`${basename(program)} ended with ${status}`);
}
const LINUX = process.arch === 'arm64' ? 'aarch64' : 'x86_64';
const SYSTEMS: Partial<Record<NodeJS.Platform, System>> = {
  darwin: {
    bundle: 'app',
    package: PACKAGES['universal-apple-darwin'][1],
    pack(built, to) {
      execFileSync('tar', ['-czf', to, '-C', join(built, '..'), basename(built)], {
        env: { ...process.env, COPYFILE_DISABLE: '1' },
      });
    },
    install(built) {
      const to = join(INSTALLED, basename(built));
      cpSync(built, to, { recursive: true, verbatimSymlinks: true });
      return join(to, 'Contents/MacOS/cardanowall-desktop');
    },
    uninstall: () => false,
  },
  linux: {
    bundle: 'appimage',
    package: PACKAGES[`${LINUX}-unknown-linux-gnu`][0]!,
    pack: (built, to) => cpSync(built, to),
    install(built) {
      const to = join(INSTALLED, basename(built));
      cpSync(built, to);
      chmodSync(to, 0o755);
      return to;
    },
    uninstall: () => false,
  },
  win32: {
    bundle: 'nsis',
    package: PACKAGES['x86_64-pc-windows-msvc'][0],
    pack: (built, to) => cpSync(built, to),
    install(built) {
      nsis(built, '/D=');
      // An installer with the rights of an administrator, as on a computer of GitHub, starts
      // the app without them, and with the environment of the user instead of its own.
      for (const name of FOR_THE_USER) reg('add', '/v', name, '/d', APART[name]);
      return ON_WINDOWS;
    },
    uninstall() {
      if (!existsSync(ON_WINDOWS)) return false;
      // Without the folder it goes on as a copy of itself, and is still at it when this one has
      // ended. With it, it leaves itself.
      nsis(join(INSTALLED, 'uninstall.exe'), '_?=');
      for (const name of FOR_THE_USER) reg('delete', '/v', name);
      return true;
    },
  },
};
const found = SYSTEMS[process.platform];
if (found === undefined) throw new Error(`there is no app for ${process.platform}`);
const system: System = found;

function build(version: string, port: number, pubkey: string): string {
  const source = (name: string): object => ({
    endpoint: `http://127.0.0.1:${port}/${name}`,
    pubkey,
  });
  const config = {
    version,
    productName: NAME,
    identifier: 'org.label309.desktop.try-update',
    plugins: { updater: { channels: { stable: source('stable'), beta: source('beta') } } },
    bundle: { macOS: { infoPlist: join(WORK, 'Environment.plist') } },
  };
  const file = join(WORK, `${version}.json`);
  writeFileSync(file, JSON.stringify(config));
  const { bundle } = system;
  run(['build', '--debug', '--features', 'e2e', '--bundles', bundle, '--config', file, '--ci']);
  const folder = join(TARGET, 'debug/bundle', bundle === 'app' ? 'macos' : bundle);
  const isIt = (name: string): boolean =>
    bundle === 'app' ? name === `${NAME}.app` : name.startsWith(`${NAME}_${version}_`);
  const name = readdirSync(folder).find(isIt);
  if (name === undefined) throw new Error(`nothing was built in ${folder}`);
  mkdirSync(join(WORK, version));
  renameSync(join(folder, name), join(WORK, version, name));
  return join(WORK, version, name);
}

// The app with the script at its window, as in `src-tauri/tests/journey/app.rs`.
class App {
  readonly #process;
  readonly #answers = new Map<number, (value: unknown) => void>();
  #last = 0;
  readonly ended: Promise<void>;

  constructor(program: string) {
    const env = { ...process.env, ...APART, APPIMAGE_EXTRACT_AND_RUN: '1' };
    this.#process = spawn(program, [], { env, stdio: ['pipe', 'pipe', 'inherit'] });
    // What was written to an app that has ended is of no interest.
    this.#process.stdin.on('error', () => {});
    this.ended = new Promise((done) => void this.#process.on('exit', () => done()));
    createInterface({ input: this.#process.stdout }).on('line', (line) => {
      if (!line.startsWith('{"id"')) return;
      const { id, value } = JSON.parse(line) as { id: number; value: unknown };
      this.#answers.get(id)?.(value);
      this.#answers.delete(id);
    });
  }

  run(script: string): Promise<unknown> {
    const id = ++this.#last;
    const answer = new Promise((done) => this.#answers.set(id, done));
    this.#process.stdin.write(`${JSON.stringify({ do: 'run', id, script })}\n`);
    return Promise.race([answer, this.ended.then(() => null), sleep(5000).then(() => null)]);
  }

  // The element with this test id, once it is as `test` wants it.
  find(id: string, test = 'true'): Promise<string> {
    const script = `(() => {
      const it = document.querySelector('[data-testid="${id}"]');
      return it !== null && (${test}) ? it.textContent : null;
    })()`;
    return until(id, async () => (await this.run(script)) as string | null);
  }

  async click(id: string): Promise<void> {
    await this.find(id, `!it.disabled && it.ariaDisabled !== 'true' && (it.click(), true)`);
  }

  async version(): Promise<string> {
    await this.run('0');
    await this.find('app-sidebar');
    const script = `window.__TAURI_INTERNALS__.invoke('app_version').then((it) => {
      document.documentElement.dataset.version = it;
    }), null`;
    await this.run(script);
    return until(
      'the version',
      async () => (await this.run('document.documentElement.dataset.version ?? null')) as string,
    );
  }

  // An app that does not end when it is told to is ended.
  async end(): Promise<void> {
    this.#process.stdin.end();
    await Promise.race([this.ended, sleep(PATIENCE)]);
    this.kill();
  }

  kill(): void {
    if (this.#process.exitCode === null && this.#process.signalCode === null) {
      this.#process.kill('SIGKILL');
    }
  }
}

// Another program that has a file open, as a virus scanner may. It ends with this one.
class Reader {
  readonly #process;
  #isOpen = false;
  #hasEnded = false;

  constructor(file: string) {
    const script = `fs.openSync(${JSON.stringify(file)}); console.log(); process.stdin.resume()`;
    const stdio = ['pipe', 'pipe', 'inherit'] as const;
    this.#process = spawn(process.execPath, ['-e', script], { stdio: [...stdio] });
    this.#process.stdout.on('data', () => void (this.#isOpen = true));
    this.#process.on('exit', () => void (this.#hasEnded = true));
  }

  async opens(): Promise<void> {
    await until('the file is open', () => this.#isOpen || null);
  }

  async end(): Promise<void> {
    // What has happened to it is known a moment later.
    await sleep(1000);
    if (this.#hasEnded) throw new Error('a program that had the file of the app open was closed');
    this.#process.stdin.end();
    await until('that program has ended', () => this.#hasEnded || null);
  }
}

rmSync(WORK, { recursive: true, force: true });
for (const folder of [HOME, INSTALLED]) mkdirSync(folder, { recursive: true });

run(['signer', 'generate', '-p', 'secret', '-w', join(WORK, 'key')]);
const pubkey = readFileSync(join(WORK, 'key.pub'), 'utf8').trim();

let bytes: Buffer = Buffer.alloc(0);
let stable: object = EMPTY_CHANNEL;
const server = createServer((request, response) => {
  if (request.url === '/stable') response.end(JSON.stringify(stable));
  else if (request.url === '/beta') response.end(JSON.stringify(EMPTY_CHANNEL));
  else response.end(bytes);
});
await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
const { port } = server.address() as AddressInfo;

// macOS starts the new version by itself, with nothing of the environment of the old one.
const escaped = (text: string): string =>
  text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
const variables = Object.entries(APART).map(
  ([key, value]) => `<key>${key}</key><string>${escaped(value)}</string>`,
);
writeFileSync(
  join(WORK, 'Environment.plist'),
  `<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>LSEnvironment</key><dict>${variables.join('')}</dict></dict></plist>
`,
);

let app: App | null = null;
try {
  const older = build(OLD, port, pubkey);
  const newer = build(NEW, port, pubkey);
  const name = ofVersion(system.package.name, NEW);
  const genuine = join(WORK, name);
  system.pack(newer, genuine);
  const key = privateKey(readFileSync(join(WORK, 'key'), 'utf8'), 'secret');
  const signature = key.sign(readFileSync(genuine), signedAs(name, NEW, new Date()));
  const offered = { url: `http://127.0.0.1:${port}/package`, signature };
  const platforms = Object.fromEntries(system.package.replaces.map((copy) => [copy, offered]));
  stable = { version: NEW, platforms };

  const program = system.install(older);
  // It is closed neither for the new version nor by the uninstaller.
  const reader = new Reader(program);
  await reader.opens();
  app = new App(program);
  const before = await app.version();
  if (before !== OLD) throw new Error(`version ${before} was installed, and not ${OLD}`);

  // A package with one other byte in the middle.
  bytes = readFileSync(genuine);
  const middle = Math.floor(bytes.length / 2);
  bytes[middle] = bytes[middle]! ^ 1;
  await app.click('sidebar-new-version');
  await app.click('update-download');
  await app.find('settings-updates', `it.dataset.problem === 'refused'`);
  console.log('A changed package was refused.');

  bytes = readFileSync(genuine);
  await app.click('update-download');
  await app.click('update-install');
  const left = await Promise.race([app.ended.then(() => true), sleep(PATIENCE)]);
  if (left !== true) throw new Error('the older version did not end');
  const starts = await until('the app has started again', () => {
    const all = readFileSync(join(APART.CW_E2E_FOLDER, 'starts'), 'utf8').trim().split('\n');
    return all.length > 1 ? all.map((start) => start.split(' ')) : null;
  });
  // The new one ends by itself: it has no input, or that of the old one. Until then it has the
  // folder of the data.
  await app.end();
  await until('the new version has ended', () =>
    isRunning(Number(starts.at(-1)![1])) ? null : true,
  );
  const versions = starts.map(([version]) => version).join();
  if (versions !== `${OLD},${NEW}`) throw new Error(`these have started: ${versions}`);
  console.log(`Version ${NEW} has started by itself.`);

  app = new App(program);
  const after = await app.version();
  if (after !== NEW) throw new Error(`version ${after} is there, and not ${NEW}`);
  console.log(`Version ${NEW} is in the place of ${OLD}.`);

  if (system.uninstall()) {
    const closed = await Promise.race([app.ended.then(() => true), sleep(1000)]);
    if (closed !== true) throw new Error('the uninstaller has not closed the app');
    if (existsSync(program)) throw new Error('the uninstaller has left the app');
    console.log('The uninstaller has closed the app and removed it.');
  }
  await app.end();
  await reader.end();
  console.log('A program that had the file of the app open was left alone.');
} finally {
  app?.kill();
  server.close();
  system.uninstall();
}
// Windows removes no file that is open, and what an app has started for its window ends a moment
// after it.
await until('the folder of the run is free', () => {
  try {
    rmSync(WORK, { recursive: true, force: true });
    return true;
  } catch {
    return null;
  }
});
// What is still waited for, although it is not needed any more, would hold up the end.
process.exit();
