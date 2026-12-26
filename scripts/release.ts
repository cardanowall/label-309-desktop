// The steps of a release, for `.github/workflows/release.yml` and for whoever does one of
// them by hand. RELEASING.md says what they are for.
//
//   node scripts/release.ts check <tag>             the tag, the version and the notes agree
//   node scripts/release.ts notes <tag>             what the release says of the version
//   node scripts/release.ts build <target>          build the app and its packages
//   node scripts/release.ts collect <target> <dir>  put what was built for a target in <dir>
//   node scripts/release.ts sign <tag> <dir>        sign the packages the app fetches
//   node scripts/release.ts channel <tag> <dir> <into> [back]
//                                                   check them, and name the version in the file of
//                                                   its channel among the files in <into>, in the
//                                                   place of a later one only with `back`
//   node scripts/release.ts empty <channel> <into>  name no version in the file of a channel
//   node scripts/release.ts prove <channel>         say whether a private key is the one of the
//                                                   channel, and not one it had before
//
// `sign` and `prove` find the private key in `UPDATE_KEY` and its password in
// `UPDATE_KEY_PASSWORD`.
//
// Only `build` runs anything that is not in this folder or in Node.js.

import { execFileSync } from 'node:child_process';
import {
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, join, resolve } from 'node:path';

import { privateKey, type PrivateKey } from './minisign.ts';
import {
  channelFile,
  channelOf,
  debianVersion,
  EMPTY_CHANNEL,
  flawOfChannels,
  isLater,
  misfit,
  notesOf,
  ofVersion,
  PACKAGES,
  REPOSITORY,
  rpmVersion,
  signedAs,
  updating,
  type Channel,
  type ChannelFile,
  type Source,
  type Target,
} from './packages.ts';

const ROOT = resolve(import.meta.dirname, '..');
const text = (path: string): string => readFileSync(join(ROOT, path), 'utf8');

interface Config {
  readonly plugins: { readonly updater: { readonly channels: Record<Channel, Source> } };
}
const channels = (): Record<Channel, Source> =>
  (JSON.parse(text('src-tauri/tauri.conf.json')) as Config).plugins.updater.channels;

// The key and the file that a version is given out with, which are the ones that the installed
// apps know.
function sourceOf(version: string): { readonly endpoint: string; readonly pubkey: string } {
  const source = channels()[channelOf(version)];
  return source.before ?? source;
}

// The crate has the version of the app, and nothing else does.
function version(): string {
  const found = /^version = "([^"]+)"$/m.exec(text('src-tauri/Cargo.toml'))?.[1];
  if (found === undefined) throw new Error('src-tauri/Cargo.toml has no version');
  return found;
}

const versionOfTag = (tag: string): string => {
  if (tag !== `v${version()}`) throw new Error(`the tag ${tag} is not of version ${version()}`);
  return version();
};

const notes = (version: string): string =>
  notesOf(version, text('CHANGELOG.md'), text('README.md'));

function check(tag: string): void {
  const of = versionOfTag(tag);
  const channel = channelOf(of);
  notes(of);
  if (!text('src-tauri/Cargo.lock').includes(`name = "cardanowall-desktop"\nversion = "${of}"`)) {
    throw new Error(`src-tauri/Cargo.lock has another version than ${of}`);
  }
  const wrong = flawOfChannels(channels());
  if (wrong !== null) throw new Error(`tauri.conf.json: ${wrong}`);
  console.log(channel);
}

function tauri(args: readonly string[]): void {
  const cli = join(ROOT, 'node_modules/@tauri-apps/cli/tauri.js');
  execFileSync(process.execPath, [cli, ...args], { cwd: ROOT, stdio: 'inherit' });
}

function known(target: string): Target {
  if (!Object.hasOwn(PACKAGES, target)) throw new Error(`nothing is built for ${target}`);
  return target as Target;
}

function build(name: string): void {
  const target = known(name);
  const kinds = PACKAGES[target].map((it) => it.bundled.split('/')[0] ?? '');
  const but = (kind: string): string =>
    kinds
      .filter((it) => it !== kind)
      .map((it) => (it === 'macos' ? 'app' : it))
      .join();
  tauri(['build', '--ci', '--target', target, '--bundles', but('rpm'), '--', '--locked']);
  if (!kinds.includes('rpm')) return;
  // The same app in a package that calls its version what RPM understands.
  const { version: of, release } = rpmVersion(version());
  const config = JSON.stringify({ version: of, bundle: { linux: { rpm: { release } } } });
  tauri(['bundle', '--ci', '--target', target, '--bundles', 'rpm', '--config', config]);
}

function collect(target: string, into: string): void {
  const of = version();
  mkdirSync(into, { recursive: true });
  const bundles = join(ROOT, 'src-tauri/target', target, 'release/bundle');
  for (const it of PACKAGES[known(target)]) {
    const from = join(bundles, ofVersion(it.bundled, of));
    const to = resolve(into, ofVersion(it.name, of));
    if (statSync(from).isDirectory()) {
      execFileSync('tar', ['-czf', to, '-C', join(from, '..'), basename(from)], {
        // Without this, macOS adds a file for the attributes of each one, and an archive with
        // those is not an app to the updater.
        env: { ...process.env, COPYFILE_DISABLE: '1' },
        stdio: 'inherit',
      });
    } else if (from.endsWith('.deb') && debianVersion(of) !== of) {
      asDebianHasIt(from, to, debianVersion(of));
    } else {
      cpSync(from, to);
    }
    console.log(basename(to));
  }
}

// The package with its version as Debian orders it, which the bundler does not take from us.
function asDebianHasIt(from: string, to: string, version: string): void {
  const folder = mkdtempSync(join(tmpdir(), 'deb-'));
  try {
    // Made by `dpkg-deb`: the folder of the package's root has the rights that the root gets.
    const root = join(folder, 'root');
    execFileSync('dpkg-deb', ['--raw-extract', from, root]);
    const control = join(root, 'DEBIAN/control');
    const said = readFileSync(control, 'utf8').replace(/^Version: .*$/m, `Version: ${version}`);
    writeFileSync(control, said);
    execFileSync('dpkg-deb', ['--root-owner-group', '--build', root, to]);
  } finally {
    rmSync(folder, { recursive: true });
  }
}

function theKey(): PrivateKey {
  const { UPDATE_KEY: key, UPDATE_KEY_PASSWORD: password } = process.env;
  if (!key || !password) throw new Error('UPDATE_KEY and UPDATE_KEY_PASSWORD have to be there');
  return privateKey(key, password);
}

function sign(tag: string, dir: string): void {
  const of = versionOfTag(tag);
  expectFiles(dir, of, false);
  const key = theKey();
  if (!key.isOf(sourceOf(of).pubkey)) throw new Error('the private key is not of this channel');
  for (const name of updating(of).keys()) {
    const said = signedAs(name, of, new Date());
    writeFileSync(join(dir, `${name}.sig`), key.sign(readFileSync(join(dir, name)), said));
    console.log(name);
  }
}

function prove(name: string): void {
  if (!theKey().isOf(theChannel(name).pubkey)) throw new Error(`this is not the key of ${name}`);
  console.log(`This is the key of ${name}.`);
}

function theChannel(name: string): Source {
  if (!Object.hasOwn(channels(), name)) throw new Error(`there is no channel "${name}"`);
  return channels()[name as Channel];
}

// Nothing goes on with a file less than a version has, and nobody gets one more.
function expectFiles(dir: string, version: string, isSigned: boolean): void {
  const there = readdirSync(dir).filter((name) => name !== 'SHA256SUMS');
  const wrong = misfit(there, version, isSigned);
  if (wrong !== null) throw new Error(wrong);
}

function channel(tag: string, dir: string, into: string, back: string): void {
  // Any version that was released, and not only the one that is checked out: a channel can be
  // put back to the one before.
  const of = tag.replace(/^v/, '');
  const { endpoint, pubkey } = sourceOf(of);
  const place = join(into, basename(endpoint));
  if (back !== 'back' && existsSync(place)) {
    // A job of an earlier release may be repeated after a later one.
    const { version: there } = JSON.parse(readFileSync(place, 'utf8')) as ChannelFile;
    if (isLater(there, of)) throw new Error(`the channel has version ${there}, which is later`);
  }
  expectFiles(dir, of, true);
  const at = `https://github.com/${REPOSITORY}/releases/download/${tag}`;
  const file = channelFile(of, pubkey, at, new Date(), (name) => readFileSync(join(dir, name)));
  write(into, endpoint, file);
}

function empty(name: string, into: string): void {
  const { endpoint, before } = theChannel(name);
  write(into, (before ?? { endpoint }).endpoint, EMPTY_CHANNEL);
}

// Write the file of a channel. The others get one that names no version if they have none.
function write(into: string, endpoint: string, file: ChannelFile): void {
  mkdirSync(into, { recursive: true });
  for (const { endpoint: other } of Object.values(channels())) {
    if (!existsSync(join(into, basename(other)))) writeOne(into, other, EMPTY_CHANNEL);
  }
  writeOne(into, endpoint, file);
}

function writeOne(into: string, endpoint: string, file: ChannelFile): void {
  const name = basename(endpoint);
  writeFileSync(join(into, name), `${JSON.stringify(file, null, 2)}\n`);
  console.log(name);
}

const [step = '', ...args] = process.argv.slice(2);
const [first = '', second = '', third = '', fourth = ''] = args;
const steps: Record<string, () => unknown> = {
  check: () => check(first),
  notes: () => process.stdout.write(notes(versionOfTag(first))),
  build: () => build(first),
  collect: () => collect(first, second),
  sign: () => sign(first, second),
  channel: () => channel(first, second, third, fourth),
  empty: () => empty(first, second),
  prove: () => prove(first),
};
const run = steps[step];
if (run === undefined) throw new Error(`there is no step "${step}"`);
run();
