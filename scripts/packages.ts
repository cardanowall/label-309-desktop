// The packages of a version, and the file that tells the app about them.
//
// The app takes a package only if the key of its channel signed these bytes as this version for
// this kind of system (`src-tauri/src/updates/channel.rs`). The same is checked here before
// anybody is told of the version, so that no app is ever sent for a package it would throw away.

import { comment, publicKey } from './minisign.ts';

export const CHANNELS = ['stable', 'beta'] as const;
export type Channel = (typeof CHANNELS)[number];

// Where the versions are given out. It is nobody's to choose: the installed apps ask only there,
// and whoever has the private keys sends them to its environments.
export const REPOSITORY = 'cardanowall/label-309-desktop';

// What `plugins.updater.channels` in `tauri.conf.json` says of a channel.
export interface Source {
  readonly endpoint: string;
  readonly pubkey: string;
  // In the version that brings a new key: the file and the key before it. The installed apps
  // know only those, so this version is signed with the old key and named in the old file.
  readonly before?: { readonly endpoint: string; readonly pubkey: string };
}

export interface Package {
  // How the file is called for everybody. `{version}` stands for the version.
  readonly name: string;
  // Where the bundler leaves it, under the folder of its target. `{rpm}` stands for the
  // version as an RPM package has it.
  readonly bundled: string;
  // The copies of the app that this package takes the place of, as they ask for it. None
  // for what is only installed by hand.
  readonly replaces: readonly string[];
}

const PRODUCT = 'CardanoWall Desktop';

// The app stops at this size (`MAX_PACKAGE_BYTES` in `src-tauri/src/updates/channel.rs`).
const MAX_PACKAGE_BYTES = 512 * 1024 * 1024;

// The packages of a version by the target they are built for.
export const PACKAGES = {
  'universal-apple-darwin': [
    {
      name: 'cardanowall-desktop-{version}-macos.dmg',
      bundled: `dmg/${PRODUCT}_{version}_universal.dmg`,
      replaces: [],
    },
    {
      name: 'cardanowall-desktop-{version}-macos.app.tar.gz',
      // Packed from the app itself: see `collect` in `release.ts`.
      bundled: `macos/${PRODUCT}.app`,
      replaces: ['darwin-aarch64-app', 'darwin-x86_64-app'],
    },
  ],
  'x86_64-pc-windows-msvc': [
    {
      name: 'cardanowall-desktop-{version}-windows-x64-setup.exe',
      bundled: `nsis/${PRODUCT}_{version}_x64-setup.exe`,
      replaces: ['windows-x86_64-nsis'],
    },
  ],
  'x86_64-unknown-linux-gnu': linux('x64', 'x86_64', ['amd64', 'amd64', 'x86_64']),
  'aarch64-unknown-linux-gnu': linux('arm64', 'aarch64', ['aarch64', 'arm64', 'aarch64']),
} as const satisfies Record<string, readonly Package[]>;

export type Target = keyof typeof PACKAGES;

// Every kind of package has names of its own for the same processor.
function linux(
  arch: string,
  asked: string,
  [appimage, deb, rpm]: readonly [string, string, string],
): readonly Package[] {
  const name = `cardanowall-desktop-{version}-linux-${arch}`;
  return [
    {
      name: `${name}.AppImage`,
      bundled: `appimage/${PRODUCT}_{version}_${appimage}.AppImage`,
      replaces: [`linux-${asked}-appimage`],
    },
    {
      name: `${name}.deb`,
      bundled: `deb/${PRODUCT}_{version}_${deb}.deb`,
      replaces: [`linux-${asked}-deb`],
    },
    {
      name: `${name}.rpm`,
      bundled: `rpm/${PRODUCT}-{rpm}.${rpm}.rpm`,
      replaces: [`linux-${asked}-rpm`],
    },
  ];
}

// A version as RPM orders it. What stands after a hyphen would make it newer than the finished
// version there, so a version to try out is an early release of the finished one.
export function rpmVersion(version: string): {
  readonly version: string;
  readonly release: string;
} {
  const [finished = '', trial] = version.split(/-(.*)/);
  return { version: finished, release: trial === undefined ? '1' : `0.${trial}` };
}

export function ofVersion(pattern: string, version: string): string {
  const rpm = rpmVersion(version);
  return pattern
    .replaceAll('{version}', version)
    .replaceAll('{rpm}', `${rpm.version}-${rpm.release}`);
}

// The packages of `version` that the app fetches by itself, by their names.
export function updating(version: string): Map<string, readonly string[]> {
  return new Map(
    Object.values(PACKAGES)
      .flat()
      .filter((it) => it.replaces.length > 0)
      .map((it) => [ofVersion(it.name, version), it.replaces]),
  );
}

// A version is a finished one (1.2.0) or one to try out (1.2.0-beta.1).
export function channelOf(version: string): Channel {
  if (!/^\d+\.\d+\.\d+(-beta\.\d+)?$/.test(version)) {
    throw new Error(`"${version}" is not a version`);
  }
  return version.includes('-') ? 'beta' : 'stable';
}

// How a Debian package calls a version. There too, what stands after a hyphen would make it newer
// than the finished one, and what stands after a tilde makes it older.
export const debianVersion = (version: string): string => version.replace('-', '~');

// The names of all files a version is given out with, with or without the signatures.
export function filesOf(version: string, isSigned: boolean): string[] {
  const all = Object.values(PACKAGES).flat();
  return all.flatMap((it) => {
    const name = ofVersion(it.name, version);
    return isSigned && it.replaces.length > 0 ? [name, `${name}.sig`] : [name];
  });
}

// Say which file of a version is missing in a folder, or which one is there and is none of it.
export function misfit(
  there: readonly string[],
  version: string,
  isSigned: boolean,
): string | null {
  const wanted = filesOf(version, isSigned);
  const missing = wanted.find((name) => !there.includes(name));
  if (missing !== undefined) return `${missing} is missing`;
  const strange = there.find((name) => !wanted.includes(name));
  return strange === undefined ? null : `${strange} is not a file of version ${version}`;
}

// What the signature of a package says of it.
export const signedAs = (name: string, version: string, date: Date): string =>
  `timestamp:${Math.floor(date.getTime() / 1000)}\tfile:${name}\tversion:${version}`;

// Say what is wrong with the package `name` of a version, or null if the app would take it.
export function flaw(
  bytes: Uint8Array,
  signature: string,
  pubkey: string,
  name: string,
  version: string,
): string | null {
  const key = publicKey(pubkey);
  if (key === null) return 'cannot be checked: the key of the channel is not one';
  if (bytes.length > MAX_PACKAGE_BYTES) return 'is larger than the app takes';
  const read = comment(bytes, signature, key);
  if ('flaw' in read) return read.flaw;
  const fields = read.said.split('\t');
  const says = (field: string): string | undefined =>
    fields.find((it) => it.startsWith(`${field}:`))?.slice(field.length + 1);
  if (says('version') !== version) return `is not signed as version ${version}`;
  return says('file') === name ? null : 'is signed under another name';
}

// Say what is wrong with what `tauri.conf.json` has of the channels, or null. An app that is
// given out with a wrong key or address could never be replaced by a newer one.
export function flawOfChannels(channels: Readonly<Record<string, Source>>): string | null {
  // Without one of them, or with one more, the app has no updates at all.
  if (Object.keys(channels).sort().join() !== [...CHANNELS].sort().join()) {
    return `the channels are not ${CHANNELS.join(' and ')}`;
  }
  const all = Object.entries(channels).flatMap(([name, { before, ...own }]) => [
    { name: `the channel "${name}"`, ...own },
    ...(before === undefined ? [] : [{ name: `"${name}" before`, ...before }]),
  ]);
  for (const { name, endpoint, pubkey } of all) {
    if (publicKey(pubkey) === null) return `${name} has no key`;
    if (!/^https:\/\/[^/]+\/.+\.json$/.test(endpoint)) return `${name} has no address of a file`;
  }
  const isUnique = (of: readonly string[]): boolean => new Set(of).size === of.length;
  if (!isUnique(all.map((it) => it.pubkey))) return 'two channels have the same key';
  // They are all in one folder.
  if (!isUnique(all.map((it) => it.endpoint.replace(/.*\//, '')))) {
    return 'two channels have the same file';
  }
  return null;
}

// The text of `tauri.conf.json` with the first keys of the channels. One that a channel has is not
// taken out of it: the installed apps know no other.
export function withKeys(
  config: string,
  keys: Readonly<Partial<Record<Channel, string>>>,
): { readonly config: string; readonly isNew: boolean } {
  let isNew = false;
  const now = Object.entries(keys).reduce((text, [channel, key]) => {
    const place = new RegExp(`("${channel}": \\{\\s*"endpoint": "[^"]*",\\s*"pubkey": ")([^"]*)`);
    const has = place.exec(text)?.[2];
    if (has === undefined) throw new Error(`tauri.conf.json has no place for a key of ${channel}`);
    if (has !== '' && has !== key) throw new Error(`tauri.conf.json has another key of ${channel}`);
    isNew ||= has === '';
    return text.replace(place, (_, start: string) => `${start}${key}`);
  }, config);
  return { config: now, isNew };
}

// The part of a Markdown text under a heading that starts so, up to the next one as high as it.
export function under(heading: string, text: string): string {
  const lines = text.split('\n');
  const start = lines.findIndex((line) => line.startsWith(heading));
  if (start === -1) throw new Error(`nothing is under "${heading}"`);
  const level = /^#+ /.exec(heading)?.[0].length ?? 0;
  const next = lines.findIndex((line, i) => {
    const marks = /^#+ /.exec(line)?.[0].length ?? Infinity;
    return i > start && marks <= level;
  });
  return lines
    .slice(start + 1, next === -1 ? undefined : next)
    .join('\n')
    .trim();
}

// The app offers only finished versions until it is told otherwise.
const TO_GET_THE_NEXT =
  'This is a version to try out. To be offered the next one of these too, choose _Beta_ in the ' +
  'app under _Settings → About → Which versions_.';

// What the release of a version says: what is new, and what somebody needs who installs it by
// hand.
export function notesOf(version: string, changelog: string, readme: string): string {
  const news = under(`## [${version}]`, changelog);
  if (news === '') throw new Error(`CHANGELOG.md says nothing of ${version}`);
  const parts = ['The first start', 'Where a file was made'].map(
    (it) => `## ${it}\n\n${under(`### ${it}`, readme)}`,
  );
  const isTrial = channelOf(version) === 'beta';
  const all = [news, ...(isTrial ? [TO_GET_THE_NEXT] : []), ...parts].join('\n\n');
  return `${all.replaceAll('<version>', version)}\n`;
}

// Whether `one` is a later version than `other`.
export function isLater(one: string, other: string): boolean {
  // Of a finished version nothing is tried out any more, so it comes after all of its trials.
  const parts = (version: string): number[] => {
    const [finished = '', trial] = version.split('-beta.');
    return [...finished.split('.'), trial ?? Infinity].map(Number);
  };
  const [ours, others] = [parts(one), parts(other)];
  const at = ours.findIndex((part, i) => part !== others[i]);
  return at !== -1 && (ours[at] ?? 0) > (others[at] ?? 0);
}

// What the app reads of a channel.
export interface ChannelFile {
  readonly version: string;
  readonly pub_date?: string;
  readonly platforms: Record<string, { readonly url: string; readonly signature: string }>;
}

// A channel that has had no version yet. An app that asks it hears of nothing new; without
// the file it could not tell that from a server that is not there.
export const EMPTY_CHANNEL: ChannelFile = { version: '0.0.0', platforms: {} };

// The file of the channel `version` is for. `read` gives a file of the release, `at` is where
// its files are for everybody. Throws unless every package is there and would be taken.
export function channelFile(
  version: string,
  pubkey: string,
  at: string,
  date: Date,
  read: (name: string) => Uint8Array,
): ChannelFile {
  const platforms: Record<string, { url: string; signature: string }> = {};
  for (const [name, replaces] of updating(version)) {
    const signature = Buffer.from(read(`${name}.sig`))
      .toString('utf8')
      .trim();
    const wrong = flaw(read(name), signature, pubkey, name, version);
    if (wrong !== null) throw new Error(`${name} ${wrong}`);
    for (const copy of replaces) platforms[copy] = { url: `${at}/${name}`, signature };
  }
  return { version, pub_date: date.toISOString(), platforms };
}
