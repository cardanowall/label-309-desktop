// Make the keys of the channels and put them where a release looks for them. It is done once,
// before the first version, by whoever gives the versions out:
//
//   node scripts/update-keys.ts [folder]
//
// It asks for a password for each channel and shows none of them. The private keys go to the
// folder (`~/label-309-keys`), which must not be in a repository, and with their passwords to the
// environments of the repository on GitHub. The public keys go to `tauri.conf.json`, which is
// then to be committed. If it stops half way, start it again: it goes on with the keys that are
// there, and takes the place of no other key.

import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';

import { run as tauri } from '@tauri-apps/cli';

import { privateKey } from './minisign.ts';
import { CHANNELS, REPOSITORY, withKeys, type Channel } from './packages.ts';

const SHORTEST_PASSWORD = 16;
const CONFIG = resolve(import.meta.dirname, '../src-tauri/tauri.conf.json');

const read = (path: string): string => readFileSync(path, 'utf8').trim();
const environmentOf = (channel: Channel): string => `update-signing-${channel}`;

// Of all the places somebody may be signed in to, the keys go to this one.
const env = { ...process.env, GH_HOST: 'github.com' };

function gh(args: readonly string[], input = ''): string {
  try {
    return execFileSync('gh', args, { input, env, encoding: 'utf8', stdio: 'pipe' });
  } catch (error) {
    const said = String((error as { stderr?: unknown }).stderr ?? error).trim();
    throw new Error(`gh ${args.slice(0, 2).join(' ')}: ${said}`, { cause: error });
  }
}

// A line that is typed or pasted. The terminal does not show it, which it is told before the
// first question and until the last answer: somebody may type ahead.
function hidden(question: string): Promise<string> {
  const { stdin, stdout } = process;
  stdout.write(question);
  stdin.resume();
  return new Promise((done, stop) => {
    let line = '';
    const take = (typed: string): void => {
      for (const key of typed) {
        if (key === '\r' || key === '\n') return end(() => done(line));
        // Ctrl+C and Ctrl+D.
        if (key === '\u0003' || key === '\u0004') return end(() => stop(new Error('stopped')));
        line = key === '\u007f' || key === '\b' ? line.slice(0, -1) : line + key;
      }
    };
    const end = (then: () => void): void => {
      stdin.off('data', take);
      stdin.pause();
      stdout.write('\n');
      then();
    };
    stdin.on('data', take);
  });
}

async function newPassword(channel: Channel, others: readonly string[]): Promise<string> {
  for (;;) {
    const password = await hidden(`A new password for the key of ${channel}: `);
    if (password.length < SHORTEST_PASSWORD) {
      console.log(`It needs at least ${SHORTEST_PASSWORD} characters.`);
    } else if (others.includes(password)) console.log('Each key needs a password of its own.');
    else if ((await hidden('Once more: ')) !== password) console.log('That was not the same.');
    else return password;
  }
}

interface Pair {
  readonly channel: Channel;
  readonly key: string;
  readonly pubkey: string;
  readonly password: string;
}

async function pair(channel: Channel, folder: string, others: readonly string[]): Promise<Pair> {
  const file = join(folder, `${channel}.key`);
  let password: string;
  if (existsSync(file)) {
    console.log(`${file} is there already.`);
    password = await hidden(`The password of the key of ${channel}: `);
  } else {
    password = await newPassword(channel, others);
    // Run in this process, so that the password is in no list of processes. In one word with its
    // option, or one that begins with a hyphen would be taken for another option, and shown.
    await tauri(['signer', 'generate', '--ci', `--password=${password}`, '-w', file], 'tauri');
  }
  const made = { channel, key: read(file), pubkey: read(`${file}.pub`), password };
  if (!privateKey(made.key, password).isOf(made.pubkey)) {
    throw new Error(`${file} and ${file}.pub are not of one pair`);
  }
  return made;
}

// Where a folder is that may not be there yet, whatever links lead to it.
function realPath(path: string): string {
  return existsSync(path) ? realpathSync(path) : join(realPath(dirname(path)), basename(path));
}

// Before anything is made: nothing of it may take the place of a key that is in use.
function expectPlace(folder: string): void {
  for (let at = folder; ; at = dirname(at)) {
    if (existsSync(join(at, '.git'))) throw new Error(`${folder} is in the repository ${at}`);
    if (at === dirname(at)) break;
  }
  const config = readFileSync(CONFIG, 'utf8');
  for (const channel of CHANNELS) {
    const file = join(folder, `${channel}.key.pub`);
    const ours = existsSync(file) ? read(file) : '';
    const { isNew } = withKeys(config, { [channel]: ours });
    const list = ['secret', 'list', '--repo', REPOSITORY, '--env', environmentOf(channel)];
    // Also says whether the environment is there and may be written to.
    const secrets = JSON.parse(gh([...list, '--json', 'name'])) as { name: string }[];
    if (isNew && secrets.length > 0) {
      throw new Error(`${environmentOf(channel)} has a key that tauri.conf.json does not know`);
    }
  }
}

async function passwordsAndKeys(folder: string): Promise<Pair[]> {
  const pairs: Pair[] = [];
  process.stdin.setEncoding('utf8').setRawMode(true);
  try {
    for (const channel of CHANNELS) {
      const others = pairs.map((it) => it.password);
      pairs.push(await pair(channel, folder, others));
    }
  } finally {
    process.stdin.setRawMode(false);
  }
  return pairs;
}

// A private key that is not the one of its public key would only show when no installed app takes
// a new version.
function writeAndProve(pairs: readonly Pair[]): void {
  const before = readFileSync(CONFIG, 'utf8');
  const pubkeys = Object.fromEntries(pairs.map(({ channel, pubkey }) => [channel, pubkey]));
  writeFileSync(CONFIG, withKeys(before, pubkeys).config);
  try {
    for (const { channel, key, password } of pairs) {
      const env = { ...process.env, UPDATE_KEY: key, UPDATE_KEY_PASSWORD: password };
      const release = join(import.meta.dirname, 'release.ts');
      execFileSync(process.execPath, [release, 'prove', channel], { env, stdio: 'inherit' });
    }
  } catch (error) {
    writeFileSync(CONFIG, before);
    throw error;
  }
}

async function main(folder: string): Promise<void> {
  if (!process.stdin.isTTY) throw new Error('this asks for passwords, so it needs a terminal');
  expectPlace(folder);
  console.log(`The keys go to ${folder} and to the environments of ${REPOSITORY}.`);
  mkdirSync(folder, { recursive: true, mode: 0o700 });
  const pairs = await passwordsAndKeys(folder);
  writeAndProve(pairs);
  for (const { channel, key, password } of pairs) {
    const to = ['--repo', REPOSITORY, '--env', environmentOf(channel)];
    gh(['secret', 'set', 'UPDATE_KEY', ...to], key);
    gh(['secret', 'set', 'UPDATE_KEY_PASSWORD', ...to], password);
    console.log(`${environmentOf(channel)} has the key and its password.`);
  }
  console.log(`
Commit the public keys: ${CONFIG}
Keep ${folder}
and both passwords in two places that do not depend on each other. GitHub gives no secret back,
and without these keys no installed app gets another version by itself.`);
}

try {
  await main(realPath(resolve(process.argv[2] ?? join(homedir(), 'label-309-keys'))));
} catch (error) {
  console.error(`Stopped: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
}
