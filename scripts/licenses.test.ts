// Whether the app has the licences of all that is in it. What the core is linked with is only
// known to Cargo, so `node scripts/licenses.ts --check` is what compares that; here is all that
// can be said without it.

import { readdirSync, readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join, resolve } from 'node:path';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
  changedTexts,
  flaws,
  isAllowed,
  kept,
  ofData,
  ofPages,
  packed,
  wrongFonts,
  type Found,
} from './licenses';
import { files } from './pdfjs-data';

const MIT = 'Permission is hereby granted, free of charge, to any person. '.repeat(10);
const one = (over: Partial<Found>): Found => ({
  name: 'one',
  version: '1.0.0',
  license: 'MIT',
  source: 'https://example.com',
  texts: [MIT],
  ...over,
});

afterEach(() => vi.unstubAllEnvs());

describe('a licence', () => {
  it.each([
    ['MIT', true],
    ['GPL-3.0-only', false],
    ['', false],
    // One of them is enough…
    ['MIT OR GPL-3.0-only', true],
    ['LGPL-2.1-or-later/Apache-2.0', true],
    // …and here both hold.
    ['MIT AND GPL-3.0-only', false],
    ['GPL-3.0-only AND MIT OR ISC', true],
    ['GPL-3.0-only AND (MIT OR ISC)', false],
    ['(MIT OR GPL-3.0-only) AND Unicode-3.0', true],
    // An exception is a part of the licence it is made to.
    ['Apache-2.0 WITH LLVM-exception', true],
    ['GPL-2.0-only WITH Font-exception-2.0', false],
    // What cannot be read allows nothing.
    ['(MIT', false],
    ['MIT ISC', false],
    ['MIT OR', false],
    ['MIT OR (ISC', false],
    ['MIT OR )', false],
    ['MIT OR ISC WITH', false],
  ])('%s: %s', (license, expected) => expect(isAllowed(license)).toBe(expected));
});

describe('what is found', () => {
  it('may not be given out without a text, or under a licence that is not allowed', () => {
    expect(flaws([one({})])).toEqual([]);
    expect(flaws([one({ texts: [] })])).toHaveLength(1);
    expect(flaws([one({ texts: ['MIT OR Apache-2.0'] })])).toHaveLength(1);
    expect(flaws([one({ license: 'AGPL-3.0-only' })])).toHaveLength(1);
  });

  it('is kept with a text once, however its lines are broken', () => {
    const { components, texts } = packed([
      one({ name: 'two', texts: [MIT.replaceAll('. ', '.\r\n')] }),
      one({}),
      one({ name: 'three', texts: [`Copyright. ${MIT}`] }),
    ]);
    expect(components.map(({ name }) => name)).toEqual(['one', 'three', 'two']);
    expect(components[0]!.texts).toEqual(components[2]!.texts);
    expect(Object.keys(texts)).toHaveLength(2);
    // Nobody can put another text in its place without that being seen.
    expect(changedTexts(texts)).toEqual([]);
    const [name = ''] = Object.keys(texts);
    expect(changedTexts({ ...texts, [name]: 'Anything goes.' })).toEqual([name]);
  });
});

describe('the file of the app', () => {
  const { components, texts } = kept();

  it('has a text and an allowed licence for each component', () => {
    const whole = components.map((it) => ({ ...it, texts: it.texts.map((name) => texts[name]!) }));
    expect(flaws(whole)).toEqual([]);
    expect(changedTexts(texts)).toEqual([]);
  });

  it('is about what is in the pages now, and in no other version', async () => {
    vi.stubEnv('NODE_ENV', 'production');
    const pages = [...(await ofPages()), ...ofData()];
    expect(components).toEqual(expect.arrayContaining([...packed(pages).components]));
    const isOfNpm = ({ source }: { source: string }): boolean =>
      source.startsWith('https://www.npmjs.com/');
    expect(components.filter(isOfNpm)).toHaveLength(pages.filter(isOfNpm).length);
  });

  it('is about the versions of libraries that the core has now', () => {
    const lock = readFileSync(resolve(import.meta.dirname, '../src-tauri/Cargo.lock'), 'utf8');
    const others = components
      .filter(({ source }) => source.startsWith('https://crates.io/'))
      .filter(({ name, version }) => !lock.includes(`name = "${name}"\nversion = "${version}"\n`));
    expect(others).toEqual([]);
  });
});

describe('the data of the PDF library', () => {
  const library = dirname(createRequire(import.meta.url).resolve('pdfjs-dist/package.json'));

  it('is all in the app, but for the texts of licences', () => {
    const served = files();
    const left = ['cmaps', 'standard_fonts'].flatMap((folder) =>
      readdirSync(join(library, folder)).filter(
        (file) => !file.startsWith('LICENSE') && !served.has(`pdfjs/${folder}/${file}`),
      ),
    );
    expect(left).toEqual([]);
  });

  it('has no font in it that is under the GPL', () => {
    expect(wrongFonts()).toEqual([]);
    const old = join(library, 'standard_fonts/LiberationSans-Regular.ttf');
    expect(wrongFonts([old])).toHaveLength(1);
  });
});
