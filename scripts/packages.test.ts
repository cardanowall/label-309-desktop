// What a version is given out with. The keys are made for this test by the Tauri CLI, which also
// signs what our own signatures are compared with.

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { privateKey } from './minisign';
import {
  channelFile,
  channelOf,
  debianVersion,
  filesOf,
  flaw,
  flawOfChannels,
  isLater,
  misfit,
  notesOf,
  rpmVersion,
  signedAs,
  updating,
  withKeys,
} from './packages';

const CLI = resolve(import.meta.dirname, '../node_modules/@tauri-apps/cli/tauri.js');
const VERSION = '1.2.0';
const AT = 'https://example.com/v1.2.0';
let folder: string;

const signer = (...args: string[]): void =>
  void execFileSync(process.execPath, [CLI, 'signer', ...args], { stdio: 'ignore' });
const path = (name: string): string => join(folder, name);
const read = (name: string): Buffer => readFileSync(path(name));
const text = (name: string): string => read(name).toString('utf8').trim();
function sign(name: string, key: string, ...more: string[]): string {
  signer('sign', '-f', path(key), '-p', 'secret', ...more, path(name));
  return text(`${name}.sig`);
}

beforeAll(() => {
  folder = mkdtempSync(join(tmpdir(), 'packages-'));
  for (const key of ['ours', 'theirs', 'third'])
    signer('generate', '-p', 'secret', '-w', path(key));
});
afterAll(() => rmSync(folder, { recursive: true }));

describe('a package', () => {
  const bytes = Buffer.from('the new app');
  const signed = (key: string, ...more: string[]): string => {
    writeFileSync(path('package'), bytes);
    return sign('package', key, ...more);
  };
  const look = (what: Buffer, signature: string, version = VERSION): string | null =>
    flaw(what, signature, text('ours.pub'), 'package', version);

  it('is what the key of the channel signed as this version', () => {
    expect(look(bytes, signed('ours', '--app-version', VERSION))).toBeNull();
    const key = privateKey(text('ours'), 'secret');
    expect(look(bytes, key.sign(bytes, signedAs('package', VERSION, new Date())))).toBeNull();
  });

  it('is nothing else', () => {
    const ours = signed('ours', '--app-version', VERSION);
    const lines = Buffer.from(ours, 'base64').toString('utf8');
    const again = (text: string): string => Buffer.from(text).toString('base64');
    const key = privateKey(text('ours'), 'secret');
    const flaws = [
      look(Buffer.from('another app'), ours),
      look(bytes, signed('theirs', '--app-version', VERSION)),
      look(bytes, signed('ours', '--app-version', '1.1.0')),
      look(bytes, signed('ours')),
      look(bytes, again(lines.replace('1.2.0', '1.3.0')), '1.3.0'),
      // The first line is not signed.
      look(
        bytes,
        again(lines.replace(/^.*/, 'trusted comment: file:package\tversion:1.3.0')),
        '1.3.0',
      ),
      look(bytes, key.sign(bytes, signedAs('another package', VERSION, new Date()))),
      look(bytes, ''),
      look(bytes, `${ours} `),
    ];
    expect(flaws).not.toContain(null);
  });
});

describe('a private key', () => {
  it('is known by its public key', () => {
    const key = privateKey(text('ours'), 'secret');
    expect(key.isOf(text('ours.pub'))).toBe(true);
    expect(key.isOf(text('theirs.pub'))).toBe(false);
  });

  it('is not opened without its password', () => {
    expect(() => privateKey(text('ours'), 'another')).toThrow();
    expect(() => privateKey(text('ours.pub'), 'secret')).toThrow();
  });
});

it('a version has all its files and no others', () => {
  const plain = filesOf(VERSION, false);
  const signed = filesOf(VERSION, true);
  expect(signed.length).toBe(plain.length + updating(VERSION).size);
  expect(misfit(plain, VERSION, false)).toBeNull();
  expect(misfit(signed, VERSION, true)).toBeNull();
  // Nobody fetches it by themselves, and without it nobody could install the first version.
  const [image = ''] = plain.filter((name) => name.endsWith('.dmg'));
  expect(
    misfit(
      signed.filter((name) => name !== image),
      VERSION,
      true,
    ),
  ).toContain(image);
  expect(misfit([...signed, 'notes.txt'], VERSION, true)).toContain('notes.txt');
  expect(misfit(filesOf('1.1.0', true), VERSION, true)).not.toBeNull();
});

it('the channels have keys and files of their own', () => {
  const at = (name: string): string => `https://example.com/${name}.json`;
  const [ours, theirs] = [text('ours.pub'), text('theirs.pub')];
  const stable = { endpoint: at('stable-1'), pubkey: ours };
  const beta = { endpoint: at('beta-1'), pubkey: theirs };
  expect(flawOfChannels({ stable, beta })).toBeNull();
  const wrong: Parameters<typeof flawOfChannels>[0][] = [
    { stable, beta: { ...beta, pubkey: '' } },
    { stable, beta: { ...beta, pubkey: `${theirs}\n` } },
    { stable, beta: { ...beta, pubkey: text('theirs') } },
    { stable, beta: { ...beta, pubkey: ours } },
    { stable, beta: { ...beta, endpoint: stable.endpoint } },
    { stable, beta: { ...beta, endpoint: at('beta-1').replace('https', 'http') } },
    { stable, beta: { ...beta, before: { endpoint: at('beta-0'), pubkey: theirs } } },
    { beta },
    { stable, beta, nightly: { endpoint: at('nightly'), pubkey: text('third.pub') } },
  ];
  expect(wrong.map(flawOfChannels)).not.toContain(null);
});

describe('the file of a channel', () => {
  const names = [...updating(VERSION).keys()];
  const make = (): ReturnType<typeof channelFile> =>
    channelFile(VERSION, text('ours.pub'), AT, new Date(0), read);

  beforeAll(() => {
    for (const name of names) {
      writeFileSync(path(name), name);
      sign(name, 'ours', '--app-version', VERSION);
    }
  });

  it('has a package for every copy of the app that replaces itself', () => {
    const { version, platforms } = make();
    expect(version).toBe(VERSION);
    expect(Object.keys(platforms).sort()).toEqual([
      'darwin-aarch64-app',
      'darwin-x86_64-app',
      'linux-aarch64-appimage',
      'linux-aarch64-deb',
      'linux-aarch64-rpm',
      'linux-x86_64-appimage',
      'linux-x86_64-deb',
      'linux-x86_64-rpm',
      'windows-x86_64-nsis',
    ]);
    for (const { url, signature } of Object.values(platforms)) {
      const name = url.slice(AT.length + 1);
      expect(flaw(read(name), signature, text('ours.pub'), name, VERSION)).toBeNull();
    }
  });

  it('is not made while the app would refuse one of them', () => {
    const last = names.at(-1)!;
    writeFileSync(path(last), 'something else');
    expect(make).toThrow(last);
    rmSync(path(last));
    expect(make).toThrow(last);
  });
});

describe('the first keys of the channels', () => {
  const config = (stable: string, beta: string): string =>
    JSON.stringify(
      {
        pubkey: '',
        channels: {
          stable: { endpoint: 'https://example.com/a.json', pubkey: stable },
          beta: { endpoint: 'https://example.com/b.json', pubkey: beta },
        },
        targets: ['app'],
      },
      null,
      2,
    );

  it('come into their places and change nothing else', () => {
    const made = withKeys(config('', ''), { stable: 'S', beta: 'B' });
    expect(made).toEqual({ config: config('S', 'B'), isNew: true });
    expect(withKeys(made.config, { stable: 'S', beta: 'B' })).toEqual({
      config: made.config,
      isNew: false,
    });
  });

  it('never take the place of others', () => {
    expect(() => withKeys(config('S', ''), { stable: 'another' })).toThrow('stable');
    expect(() => withKeys(config('S', ''), { stable: '' })).toThrow('stable');
    expect(() => withKeys('{}', { beta: 'B' })).toThrow('beta');
  });
});

it('a release says what is new in this version, and how to install it', () => {
  const changelog = '# Changelog\n\n## [1.2.0]\n\nNew.\n\n### More\n\nToo.\n\n## [1.1.0]\n\nOld.\n';
  const readme = readFileSync(resolve(import.meta.dirname, '../README.md'), 'utf8');
  const notes = notesOf('1.2.0', changelog, readme);
  expect(notes).toMatch(/^New\.\n\n### More\n\nToo\.\n\n## /);
  expect(notes).not.toContain('Old.');
  expect(notes).toContain('--source-ref refs/tags/v1.2.0');
  // On the page of a release, an address goes nowhere that is only good next to the README.
  const links = [...notes.matchAll(/\]\(([^)]*)\)/g)].map(([, to = '']) => to);
  expect(links.filter((to) => !to.startsWith('https://'))).toEqual([]);
  expect(notes).not.toContain('_Beta_');
  const trial = changelog.replace('[1.2.0]', '[1.3.0-beta.1]');
  expect(notesOf('1.3.0-beta.1', trial, readme)).toContain('_Beta_');
  expect(() => notesOf('1.3.0', changelog, readme)).toThrow();
  expect(() => notesOf('1.2.0', '## [1.2.0]\n\n## [1.1.0]\n', readme)).toThrow();
});

it('a version that is tried out goes to the beta channel only', () => {
  expect(channelOf('1.2.0')).toBe('stable');
  expect(channelOf('1.3.0-beta.1')).toBe('beta');
  for (const wrong of ['1.2', 'v1.2.0', '1.2.0 ', '1.3.0-rc.1', '']) {
    expect(() => channelOf(wrong)).toThrow();
  }
});

it('a version is later than another as the app has it', () => {
  const inOrder = ['0.0.0', '1.2.0-beta.2', '1.2.0-beta.10', '1.2.0', '1.10.0-beta.1', '1.10.0'];
  for (const [i, one] of inOrder.entries()) {
    expect(inOrder.filter((other) => isLater(one, other))).toEqual(inOrder.slice(0, i));
  }
});

// RPM compares the versions first and then the releases, each part by part.
it('a finished version is newer to the systems than the ones that were tried out before it', () => {
  expect(rpmVersion('1.3.0-beta.2')).toEqual({ version: '1.3.0', release: '0.beta.2' });
  expect(rpmVersion('1.3.0')).toEqual({ version: '1.3.0', release: '1' });
  // For Debian a tilde comes before the end of the version.
  expect(debianVersion('1.3.0-beta.2')).toBe('1.3.0~beta.2');
  expect(debianVersion('1.3.0')).toBe('1.3.0');
});
