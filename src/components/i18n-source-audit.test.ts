// Source-side i18n audit — catches the regression class where user-visible copy
// is hardcoded into a component instead of going through `useTranslations`.
//
// The runtime i18n catalog (`src/messages/en.json`) only helps if every visible
// string actually resolves through `t(...)`. A developer who writes a bare JSX
// sentence (`<p>Something happened.</p>`) or a literal `placeholder="Type here"`
// ships an English string that never translates and never appears in any locale
// file. This audit scans `src/components` for exactly those two shapes.
//
// It is deliberately LOW-FALSE-POSITIVE, not exhaustive:
//   - It flags bare JSX text nodes that read like a sentence (two+ prose words),
//     and string-literal values of the visible props `placeholder` / `title` /
//     `alt`.
//   - Accessible-NAME props ARE now in scope: `aria-label`, `ariaLabel`, any
//     `*AriaLabel` (e.g. `fingerprintAriaLabel`, `listAriaLabel`, `detailAriaLabel`),
//     `copyLabel`, `closeLabel`, `srLabel`, and `screenReaderLabel`. A hardcoded
//     accessible name never translates and is invisible to a sighted reviewer, so
//     any string-literal value on these props is flagged — single words included
//     (unlike visible prose, a one-word name like "Content" is a valid accessible
//     name, so the two-word sentence filter is NOT applied here). A `{t(...)}`
//     value passes.
//   - It still IGNORES data-* tokens, test ids, enum/union values, class names,
//     and URLs. Those are not user-visible copy and scanning them would drown real
//     findings in noise.
//   - Strings assigned to variables are out of reach of a regex scan; the primary
//     guard against those is code review. This test exists to catch the common,
//     high-signal cases cheaply.
//
// A positive-control test proves the detector actually fires, so a future change
// that silently breaks the regex can't turn this into a vacuously-passing test.
//
// Component sources are pulled in as raw strings through Vite's `import.meta.glob`
// (no Node `fs`), so this runs under the app's browser-oriented tsconfig without
// pulling Node types into the renderer's type surface.

import { describe, expect, it } from 'vitest';

import enCatalog from '../messages/en.json';

// Every component source under this directory (recursively) as a raw string,
// keyed by its path relative to this file. Test files are excluded: they render
// throwaway fixture markup (`<div>detail body</div>`) that is not shipped copy.
const SOURCES = import.meta.glob(['./**/*.tsx', '!./**/*.test.tsx'], {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

// Replace comment bodies with spaces (preserving newlines) so commented-out
// example JSX never registers as a real finding.
function stripComments(source: string): string {
  const noBlock = source.replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, ' '));
  return noBlock.replace(
    /(^|[^:\\])\/\/[^\n]*/g,
    (full: string, p1: string) => p1 + ' '.repeat(full.length - p1.length),
  );
}

interface Finding {
  readonly file: string;
  readonly line: number;
  readonly kind: 'jsx-text' | 'prop-literal' | 'accessible-name';
  readonly text: string;
}

// A JSX text node lives between a tag-closing `>` and the next `<`, on a SINGLE
// line, containing only prose characters. The single-line + prose-only filter is
// what makes this reliable in TSX: it rejects generics (`Promise<void>`),
// comparisons (`count > 0 && …`), and code spans, which otherwise masquerade as
// `>…<` text.
const TEXT_NODE = /(>)([^<>{}\n]*)</g;
// Two+ prose words: a 2+ letter word, whitespace, then another letter.
const SENTENCE = /[A-Za-z][A-Za-z']+\s+[A-Za-z]/;
// Prose alphabet — no `;`, `=`, `&`, `|`, backtick, brackets: those betray code.
const PROSE_ONLY = /^[A-Za-z0-9 ,.'’“”"!?:%()·—–\-/]+$/;
// A final backstop for code that slips past the prose alphabet on one line.
const CODEISH = /[=&|`]|\)\s*[:;]|=>|\(\)/;
// Visible-text props whose bare string-literal value is almost certainly copy.
const VISIBLE_PROP = /\b(placeholder|title|alt)\s*=\s*(['"])([^'"]*)\2/g;
// Accessible-NAME props: `aria-label`, `ariaLabel`, any `*AriaLabel`, plus the
// custom name props. A string-literal value on any of these is a hardcoded
// accessible name that never translates. Both the plain-attribute form
// (`prop="x"` / `prop='x'`) and the JSX-expression string form (`prop={'x'}` /
// `prop={"x"}`) are caught; a `{t(...)}` value is not a string literal and passes.
// No two-word sentence filter here — a single-word accessible name is valid copy.
const ACCESSIBLE_NAME_PROP =
  /\b(aria-label|[A-Za-z]*[Aa]riaLabel|copyLabel|closeLabel|srLabel|screenReaderLabel)\s*=\s*(?:(['"])([^'"]*)\2|\{\s*(['"])([^'"]*)\4\s*\})/g;

function lineOf(source: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < source.length; i += 1) {
    if (source.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

function scanSource(source: string, file: string): Finding[] {
  const clean = stripComments(source);
  const out: Finding[] = [];

  TEXT_NODE.lastIndex = 0;
  for (let m = TEXT_NODE.exec(clean); m !== null; m = TEXT_NODE.exec(clean)) {
    const text = m[2].trim();
    if (text.length < 3) continue;
    if (!SENTENCE.test(text)) continue;
    if (!PROSE_ONLY.test(text)) continue;
    if (CODEISH.test(text)) continue;
    out.push({ file, line: lineOf(clean, m.index), kind: 'jsx-text', text });
  }

  VISIBLE_PROP.lastIndex = 0;
  for (let m = VISIBLE_PROP.exec(clean); m !== null; m = VISIBLE_PROP.exec(clean)) {
    const text = m[3].trim();
    if (!SENTENCE.test(text)) continue;
    out.push({ file, line: lineOf(clean, m.index), kind: 'prop-literal', text });
  }

  ACCESSIBLE_NAME_PROP.lastIndex = 0;
  for (let m = ACCESSIBLE_NAME_PROP.exec(clean); m !== null; m = ACCESSIBLE_NAME_PROP.exec(clean)) {
    // The literal is captured either as a plain attribute value (group 3) or as a
    // string inside a JSX expression container (group 5). No sentence filter: a
    // one-word accessible name is valid copy that must still be localized.
    const text = (m[3] ?? m[5] ?? '').trim();
    out.push({ file, line: lineOf(clean, m.index), kind: 'accessible-name', text });
  }

  return out;
}

// Curated allowlist of literals that are legitimately bare (e.g. a brand token or
// a technical sample). Empty today — the component tree routes every user-visible
// string through `useTranslations`. Add an entry ONLY with a one-line
// justification for why the literal must stay bare.
const ALLOWLIST: ReadonlyArray<RegExp> = [];

function isAllowed(text: string): boolean {
  return ALLOWLIST.some((re) => re.test(text));
}

// Every module that is shipped, to look for the keys it asks for.
const MODULES = Object.values(
  import.meta.glob(['../**/*.{ts,tsx}', '!../**/*.test.{ts,tsx}', '!../test-support/**'], {
    query: '?raw',
    import: 'default',
    eager: true,
  }) as Record<string, string>,
);

type Catalog = { readonly [key: string]: string | Catalog };

function pathsOf(catalog: Catalog, above: readonly string[] = []): string[][] {
  return Object.entries(catalog).flatMap(([key, value]) =>
    typeof value === 'string' ? [[...above, key]] : pathsOf(value, [...above, key]),
  );
}

// The messages that no module could ask for: none names both the first part of the path
// and the last, as they are named in `useTranslations('…')` and `t('…')`.
function unusedIn(catalog: Catalog, modules: readonly string[]): string[] {
  return pathsOf(catalog)
    .filter((path) => {
      const first = new RegExp(`['"\`]${path[0]}['"\`.]`);
      const last = new RegExp(`['"\`.]${path.at(-1)}['"\`]`);
      return !modules.some((source) => first.test(source) && last.test(source));
    })
    .map((path) => path.join('.'));
}

describe('i18n source audit — no message nobody shows', () => {
  it('finds a message that is not asked for', () => {
    const catalog = { chrome: { retry: 'Try again', more: 'More' }, verify: { more: 'More' } };
    const module = `const t = useTranslations('chrome'); t('retry'); t('more');`;
    expect(unusedIn(catalog, [module])).toEqual(['verify.more']);
  });

  it('has no such message in the catalog', () => {
    // The names of the screens are asked for by their routes, which are named elsewhere.
    const { nav: _, ...catalog } = enCatalog;
    expect(unusedIn(catalog, MODULES)).toEqual([]);
  });
});

describe('i18n source audit — no hardcoded user-visible copy in components', () => {
  it('detector fires on a hardcoded sentence and a literal placeholder (positive control)', () => {
    const synthetic = [
      'export function Demo() {',
      '  return (',
      '    <div>',
      '      <p>This sentence was never translated.</p>',
      '      <input placeholder="Type your name here" />',
      '      <span>{t("ok")}</span>',
      '    </div>',
      '  );',
      '}',
    ].join('\n');
    const found = scanSource(synthetic, 'synthetic.tsx');
    // The bare sentence and the placeholder are flagged; the {t(...)} expression
    // is not.
    expect(found.map((f) => f.kind).sort()).toEqual(['jsx-text', 'prop-literal']);
    expect(found.some((f) => f.text === 'This sentence was never translated.')).toBe(true);
    expect(found.some((f) => f.text === 'Type your name here')).toBe(true);
  });

  it('detector fires on hardcoded accessible names, and passes a localized one (positive control)', () => {
    const synthetic = [
      'export function Demo() {',
      '  return (',
      '    <>',
      '      <main aria-label="Content" />',
      "      <Fingerprint ariaLabel='Signer fingerprint' />",
      '      <Row fingerprintAriaLabel={"Signing key fingerprint"} />',
      "      <Field copyLabel={'Copy storage URI'} />",
      '      <nav aria-label={t("navAria")} />',
      '    </>',
      '  );',
      '}',
    ].join('\n');
    const found = scanSource(synthetic, 'synthetic.tsx').filter(
      (f) => f.kind === 'accessible-name',
    );
    // Every hardcoded form — plain, single-quoted, {"…"}, and {'…'} — is caught,
    // single words ("Content") included; the {t(...)} value is not flagged.
    expect(found.map((f) => f.text).sort()).toEqual([
      'Content',
      'Copy storage URI',
      'Signer fingerprint',
      'Signing key fingerprint',
    ]);
  });

  it('scans a meaningful number of component files (glob sanity check)', () => {
    expect(Object.keys(SOURCES).length).toBeGreaterThan(20);
  });

  it('every component routes user-visible copy through the catalog', () => {
    const findings: Finding[] = [];
    for (const [file, source] of Object.entries(SOURCES)) {
      for (const f of scanSource(source, file)) {
        if (isAllowed(f.text)) continue;
        findings.push(f);
      }
    }
    const report = findings
      .map((f) => `  ${f.file}:${f.line}  [${f.kind}]  «${f.text}»`)
      .join('\n');
    expect(
      findings,
      `${findings.length} hardcoded user-visible string(s) found in components. ` +
        `Route each through useTranslations and add the key to src/messages/en.json, ` +
        `or (if genuinely not copy) add it to the audit allowlist with a justification:\n${report}`,
    ).toEqual([]);
  });
});
