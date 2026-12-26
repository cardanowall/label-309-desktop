// The licences of what others made and a package of the app has in it: their code, their fonts
// and their data. The app shows them (`src/components/settings/licenses.tsx`), and may only be
// given out with them.
//
//   node scripts/licenses.ts          collect them into `src/licenses.json`
//   node scripts/licenses.ts --check  say what in that file is not so any more
//
// Neither passes while there is something without a text, or under a licence that is not in
// `ALLOWED`. For the first, `BY_HAND` has the texts that a package does not bring along. The
// second is a question for whoever gives the app out, not for whoever adds a library.

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { basename, dirname, join, relative, resolve, sep } from 'node:path';

import { build } from 'vite';

import { PACKAGES } from './packages.ts';
import { DATA, files as dataFiles } from './pdfjs-data.ts';
import type { Component, Licenses } from '../src/lib/licenses.ts';

// A component with its texts themselves, not their names.
export type Found = Component;

const ROOT = resolve(import.meta.dirname, '..');
const CORE = join(ROOT, 'src-tauri');
const KEPT = join(ROOT, 'src/licenses.json');
const TEXTS = join(ROOT, 'scripts/licenses');

// The licences that let the app be given out under its own, which is Apache-2.0. MPL-2.0 is
// among them for libraries that are used as they are: it asks for their source code, and every
// component is shown with the place where it is.
const ALLOWED: ReadonlySet<string> = new Set([
  '0BSD',
  'Apache-2.0',
  'Apache-2.0 WITH LLVM-exception',
  'BSD-2-Clause',
  'BSD-3-Clause',
  'BSL-1.0',
  'CC0-1.0',
  'ISC',
  'MIT',
  'MIT-0',
  'MPL-2.0',
  'OFL-1.1',
  'Unicode-3.0',
  'Unlicense',
  'Zlib',
]);

// Whether the app may have something in it that is under `license`: under all that is joined by
// AND, and under one of what is joined by OR, or by a slash as it was written once.
export function isAllowed(license: string): boolean {
  const words = license.replaceAll('/', ' OR ').match(/[()]|[^\s()]+/g) ?? [];
  // Where one licence is enough, the other one can still be no licence at all.
  let isWhole = true;
  const name = (): string => {
    const word = words.shift() ?? '';
    isWhole &&= !['', '(', ')', 'AND', 'OR', 'WITH'].includes(word);
    return word;
  };
  const one = (): boolean => {
    if (words[0] === '(') {
      words.shift();
      const inside = any();
      isWhole &&= words.shift() === ')';
      return inside;
    }
    const license = name();
    if (words[0] !== 'WITH') return ALLOWED.has(license);
    words.shift();
    return ALLOWED.has(`${license} WITH ${name()}`);
  };
  const joinedBy = (joint: string, part: () => boolean): boolean[] => {
    const parts = [part()];
    while (words[0] === joint) {
      words.shift();
      parts.push(part());
    }
    return parts;
  };
  const all = (): boolean => joinedBy('AND', one).every(Boolean);
  const any = (): boolean => joinedBy('OR', all).some(Boolean);
  return any() && isWhole && words.length === 0;
}

// Texts that the authors have and their package leaves out, as they are in their repository.
const BY_HAND: readonly { readonly of: RegExp; readonly file: string }[] = [
  // https://github.com/dropbox/rust-alloc-no-stdlib
  { of: /^alloc-stdlib$/, file: 'alloc-stdlib.txt' },
  // https://github.com/DoumanAsh/clipboard-win, whose author has the text in error-code
  { of: /^clipboard-win$/, file: 'clipboard-win.txt' },
  // https://github.com/OpenByteDev/dlopen2
  { of: /^dlopen2(_derive)?$/, file: 'dlopen2.txt' },
  // https://github.com/tauri-apps/libappindicator-rs
  { of: /^libappindicator(-sys)?$/, file: 'libappindicator.txt' },
  // https://github.com/h4llow3En/mac-notification-sys
  { of: /^mac-notification-sys$/, file: 'mac-notification-sys.txt' },
  // https://github.com/madsmtm/objc2
  { of: /^(block2|dispatch2|objc2(-.+)?)$/, file: 'objc2.txt' },
  // https://github.com/specta-rs/specta and https://github.com/specta-rs/tauri-specta
  { of: /^(tauri-)?specta(-.+)?$/, file: 'specta.txt' },
  // https://github.com/wravery/webview2-rs
  { of: /^webview2-com(-.+)?$/, file: 'webview2-rs.txt' },
];

// What comes with a component and is of somebody else, which its package does not say.
const WITHIN: readonly {
  readonly of: string;
  readonly name: string;
  readonly license: string;
  readonly source: string;
  readonly file: string;
}[] = [
  {
    of: 'webview2-com-sys',
    name: 'Microsoft Edge WebView2 Loader',
    license: 'BSD-3-Clause',
    source: 'https://www.nuget.org/packages/Microsoft.Web.WebView2',
    file: 'webview2-loader.txt',
  },
  // The build of the library for older webviews has what these lack from there.
  {
    of: 'pdfjs-dist',
    name: 'core-js',
    license: 'MIT',
    source: 'https://github.com/zloirock/core-js',
    file: 'core-js.txt',
  },
  // Its worker is one file, with this in it.
  {
    of: 'pdfjs-dist',
    name: 'Brotli decoder in JavaScript',
    license: 'MIT',
    source: 'https://github.com/google/brotli',
    file: 'brotli.txt',
  },
];

// Folders of a package that are not built into the app. The library is the one of the system.
const NOT_BUILT: Readonly<Record<string, string>> = { 'libdbus-sys': 'vendor' };

const byHand = (file: string): string => readFileSync(join(TEXTS, file), 'utf8');

const IS_LICENSE = /^((un)?licen[cs]e|copying|copyright|notice)([-_.].*)?$/i;
const IS_CODE = /\.(rs|py|js|ts|html|tmpl)$/i;

// The texts in the folder of a package. A library in C brings those of its parts in theirs.
function textsIn(folder: string, notBuilt?: string): string[] {
  const all = readdirSync(folder, { recursive: true, withFileTypes: true })
    .filter((one) => one.isFile())
    .map((one) => join(one.parentPath, one.name));
  return all
    .filter((path) => {
      const [first = ''] = relative(folder, path).split(sep);
      if (first === 'node_modules' || first === notBuilt) return false;
      const isInFolderOfThem = /^licen[cs]es$/i.test(basename(dirname(path)));
      return (IS_LICENSE.test(basename(path)) || isInFolderOfThem) && !IS_CODE.test(path);
    })
    .sort()
    .map((path) => readFileSync(path, 'utf8'));
}

function found(name: string, version: string, license: string, source: string, at: string): Found {
  const own = textsIn(at, NOT_BUILT[name]);
  const texts =
    own.length > 0
      ? own
      : BY_HAND.filter(({ of }) => of.test(name)).map(({ file }) => byHand(file));
  return { name, version, license, source, texts };
}

const cargo = (...args: string[]): string =>
  execFileSync('cargo', [...args, '--locked'], {
    cwd: CORE,
    encoding: 'utf8',
    maxBuffer: 2 ** 28,
    stdio: ['ignore', 'pipe', 'inherit'],
  });

// The libraries that are linked into the core, on any of the systems it is built for. What only
// builds it is not among them.
export function ofCore(): Found[] {
  const targets = Object.keys(PACKAGES).flatMap((target) =>
    target === 'universal-apple-darwin'
      ? ['aarch64-apple-darwin', 'x86_64-apple-darwin']
      : [target],
  );
  const linked = new Set(
    targets.flatMap((target) =>
      cargo(
        ...['tree', '--target', target, '--edges', 'normal,no-proc-macro'],
        ...['--prefix', 'none', '--format', '{p}'],
      )
        .split('\n')
        .map((line) => line.split(' ').slice(0, 2).join(' ')),
    ),
  );
  const { packages } = JSON.parse(cargo('metadata', '--format-version', '1')) as {
    packages: { name: string; version: string; license: string | null; manifest_path: string }[];
  };
  const libraries = packages
    .filter(({ name, version }) => linked.has(`${name} v${version}`))
    // The app, and the library of the standard, are ours.
    .filter(({ name }) => name !== 'cardanowall-desktop' && name !== 'cardanowall')
    .map(({ name, version, license, manifest_path }) => {
      const source = `https://crates.io/crates/${name}/${version}`;
      return found(name, version, license ?? '', source, dirname(manifest_path));
    });
  const rust = {
    name: 'Rust standard library',
    license:
      '(MIT OR Apache-2.0) AND MIT AND Zlib AND Unicode-3.0 AND Apache-2.0 WITH LLVM-exception',
    source: 'https://github.com/rust-lang/rust',
    texts: [byHand('rust-standard-library.txt')],
  };
  return [...libraries, rust];
}

// What builds the pages, and puts something of its own into them.
function builders(): string[] {
  const folder = (name: string, of: string): string =>
    dirname(createRequire(of).resolve(`${name}/package.json`));
  const vite = folder('vite', import.meta.url);
  return [
    folder('tailwindcss', import.meta.url),
    vite,
    folder('rolldown', join(vite, 'package.json')),
  ];
}

// The packages that the pages have something of, as a build of them has it.
export async function ofPages(): Promise<Found[]> {
  const files = new Set<string>();
  await build({
    root: ROOT,
    logLevel: 'error',
    build: { write: false },
    plugins: [
      {
        name: 'whose-it-is',
        generateBundle(_, bundle) {
          for (const one of Object.values(bundle)) {
            if (one.type === 'chunk') Object.keys(one.modules).forEach((id) => files.add(id));
            else one.originalFileNames.forEach((name) => files.add(resolve(ROOT, name)));
          }
        },
      },
    ],
  });
  const folders = [...files].flatMap(
    (path) => /^.*[\\/]node_modules[\\/](@[^\\/]+[\\/])?[^\\/]+(?=[\\/])/.exec(path)?.[0] ?? [],
  );
  return [...new Set([...folders, ...builders()])].map((folder) => {
    const { name, version, license } = JSON.parse(
      readFileSync(join(folder, 'package.json'), 'utf8'),
    ) as { name: string; version: string; license?: string };
    const source = `https://www.npmjs.com/package/${name}/v/${version}`;
    const texts = readdirSync(folder)
      .filter((file) => IS_LICENSE.test(file) && !IS_CODE.test(file))
      .sort()
      .map((file) => readFileSync(join(folder, file), 'utf8'))
      // A tool goes on with the licences of what it is made of, none of which is in the pages.
      .map((text) => text.split(/^# Licenses of bundled dependencies$/m)[0] ?? text);
    return { name, version, license: license ?? '', source, texts };
  });
}

// The data of the PDF library, which is of others than the library.
export function ofData(): Found[] {
  return DATA.map(({ folder: _, files: __, at, texts, ...one }) => ({
    ...one,
    texts: texts.map((file) => readFileSync(join(at, file), 'utf8')),
  }));
}

// What a TrueType font says of its own licence, in English.
export function licenseOfFont(font: Buffer): string {
  const LICENSE = 13;
  const count = font.readUInt16BE(4);
  const table = Array.from({ length: count }, (_, index) => 12 + 16 * index).find(
    (at) => font.toString('latin1', at, at + 4) === 'name',
  );
  if (table === undefined) return '';
  const names = font.subarray(font.readUInt32BE(table + 8));
  const texts = names.subarray(names.readUInt16BE(4));
  for (let at = 6; at < 6 + 12 * names.readUInt16BE(2); at += 12) {
    const [platform, , language, name, length, offset] = Array.from({ length: 6 }, (_, field) =>
      names.readUInt16BE(at + 2 * field),
    ) as [number, number, number, number, number, number];
    if (platform !== 3 || language !== 0x409 || name !== LICENSE) continue;
    return Buffer.from(texts.subarray(offset, offset + length))
      .swap16()
      .toString('utf16le');
  }
  return '';
}

// The fonts of the data that are not under the licence which is shown for them. The library
// brings one of the same name along that is under the GPL.
export function wrongFonts(paths: Iterable<string> = dataFiles().values()): string[] {
  return [...paths]
    .filter((path) => path.endsWith('.ttf'))
    .filter((path) => !/SIL Open Font License/i.test(licenseOfFont(readFileSync(path))))
    .map((path) => `${path} is not under the SIL Open Font License`);
}

async function ofAll(): Promise<Found[]> {
  const packages = [...ofCore(), ...(await ofPages()), ...ofData()];
  const within = WITHIN.filter(({ of }) => packages.some(({ name }) => name === of));
  return [
    ...packages,
    ...within.map(({ of: _, file, ...one }) => ({ ...one, texts: [byHand(file)] })),
  ];
}

// What keeps the app from being given out with these.
export function flaws(components: readonly Found[]): string[] {
  return components.flatMap(({ name, version, license, texts }) => {
    const it = [name, version].filter(Boolean).join(' ');
    return [
      ...(isAllowed(license) ? [] : [`${it} is under "${license}", which is not allowed`]),
      // A few words that only name the licence are not it.
      ...(texts.some((text) => text.length > 500) ? [] : [`${it} has no text of its licence`]),
    ];
  });
}

// What a text goes by in the file: the same one has one name, however its lines are broken.
export function nameOf(text: string): string {
  const words = text.split(/\s+/).filter(Boolean).join(' ');
  return createHash('sha256').update(words).digest('hex').slice(0, 8);
}

// The file for the app, with each text once.
export function packed(components: readonly Found[]): Licenses {
  const texts = new Map<string, string>();
  const keep = (text: string): string => {
    const name = nameOf(text);
    if (!texts.has(name))
      texts.set(
        name,
        text
          .replaceAll('\r', '')
          .replace(/[ \t]+$/gm, '')
          .trim(),
      );
    return name;
  };
  const order = ({ name, version = '' }: Found): string => `${name.toLowerCase()} ${version}`;
  const sorted = [...components].sort((a, b) => (order(a) < order(b) ? -1 : 1));
  return {
    components: sorted.map((one) => ({ ...one, texts: [...new Set(one.texts.map(keep))] })),
    texts: Object.fromEntries(texts),
  };
}

// As Prettier has it: a short list is on one line.
export function written(licenses: Licenses): string {
  const lines = JSON.stringify(licenses, null, 2);
  const names = /"texts": \[\n\s+([^\]]{1,80}?)\n\s+\]/g;
  return `${lines.replace(names, (_, all: string) => `"texts": [${all.replace(/\s+/g, ' ')}]`)}\n`;
}

// The texts of the file that are others than their names say.
export const changedTexts = (texts: Licenses['texts']): string[] =>
  Object.entries(texts).flatMap(([name, text]) => (nameOf(text) === name ? [] : [name]));

export const kept = (): Licenses => JSON.parse(readFileSync(KEPT, 'utf8')) as Licenses;

async function main(check: boolean): Promise<string[]> {
  const all = await ofAll();
  const problems = [...flaws(all), ...wrongFonts()];
  if (problems.length > 0) return problems;
  const now = packed(all);
  if (!check) {
    writeFileSync(KEPT, written(now));
    return [];
  }
  const line = (one: Component): string => JSON.stringify(one);
  const { components, texts } = kept();
  const names = new Set(Object.keys(texts));
  const before = new Set(components.map(line));
  const after = new Set(now.components.map(line));
  const differences = [
    ...[...after].filter((one) => !before.has(one)).map((one) => `not in the file: ${one}`),
    ...[...before].filter((one) => !after.has(one)).map((one) => `not in the app: ${one}`),
    ...Object.keys(now.texts)
      .filter((name) => !names.delete(name))
      .map((name) => `not in the file: the text ${name}`),
    ...[...names].map((name) => `not needed: the text ${name}`),
    ...changedTexts(texts).map((name) => `not the text it was: ${name}`),
  ];
  return differences.length === 0
    ? []
    : [...differences, 'Run `node scripts/licenses.ts` and look at what it changes.'];
}

if (import.meta.main) {
  const problems = await main(process.argv.includes('--check'));
  problems.forEach((problem) => console.error(problem));
  if (problems.length > 0) process.exitCode = 1;
}
