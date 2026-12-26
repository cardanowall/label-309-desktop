// ICU placeholder + plural/select-arm parity across all ten locales.
//
// For every string leaf, the ICU message is parsed to an AST (never regex —
// `#` inside a plural body is a pound token, not a placeholder, and only the
// AST distinguishes the two). From that AST we derive:
//
//   * the set of argument NAMES the message references (`{name}`, and the
//     controlling arg of a `{name, plural|select|…}` construct);
//   * for each plural construct, the arm keys it supplies;
//   * for each select construct, the case keys it supplies, indexed by the
//     controlling arg name.
//
// Three properties are then asserted per non-EN locale (plural-arm coverage is
// asserted for EN too, since EN's own arms must satisfy its CLDR minimum):
//
//   1. Placeholder parity — the locale's argument-name set for a given key
//      equals EN's, byte-for-byte and case-sensitive. Catches `{count}`
//      mistranslated to `{n}`, a dropped `{amount}`, or a stray extra arg.
//
//   2. Plural-arm coverage — every plural construct supplies the CLDR plural
//      categories its LANGUAGE actually reaches for representative integers,
//      derived per locale from `Intl.PluralRules`. A reachable category is
//      satisfied by either its keyword arm (`one`, `few`, `many`, …) or — only
//      where every sampled integer in that category carries an exact `=n` arm —
//      by those exact arms. This is genuinely locale-aware: in English/CJK `1`
//      is the sole member of its category, so `=1` alone covers it; in Russian
//      `one` also spans 21, 31, 101 …, so an `=1`-only message does NOT cover
//      `one` — the `one` keyword (or an exact arm for every such value) is
//      required. Every plural must additionally terminate with an `other` arm.
//      (The ru + CJK catalogs legitimately carry `=1 {…}` alongside `other {…}`
//      for `compose.confirmBody` / `certificate.buildLeafHint`; ru also spells
//      the `one` keyword there, so it stays covered.)
//
//   3. Select-case parity — for each select construct EN carries, the locale
//      supplies the same explicit case set (its case keys are code-driven
//      switch values, identical in every language) plus `other`.

import {
  type MessageFormatElement,
  isArgumentElement,
  isDateElement,
  isNumberElement,
  isPluralElement,
  isSelectElement,
  isTagElement,
  isTimeElement,
  parse,
} from '@formatjs/icu-messageformat-parser';
import { describe, expect, it } from 'vitest';

import { ALL_LOCALE_MESSAGES, type LocaleName } from './_test-helpers';

interface IcuShape {
  /** Every argument name the message references. */
  args: Set<string>;
  /** One entry per plural/selectordinal construct: its arm keys. */
  plurals: Array<{ arg: string; arms: string[] }>;
  /** Case keys per select construct, indexed by the controlling arg name. */
  selects: Map<string, Set<string>>;
}

function collect(elements: MessageFormatElement[], shape: IcuShape): void {
  for (const el of elements) {
    if (isArgumentElement(el) || isNumberElement(el) || isDateElement(el) || isTimeElement(el)) {
      shape.args.add(el.value);
    } else if (isPluralElement(el)) {
      shape.args.add(el.value);
      shape.plurals.push({ arg: el.value, arms: Object.keys(el.options) });
      for (const [, option] of Object.entries(el.options)) {
        collect(option.value, shape);
      }
    } else if (isSelectElement(el)) {
      shape.args.add(el.value);
      const cases = shape.selects.get(el.value) ?? new Set<string>();
      for (const [key, option] of Object.entries(el.options)) {
        cases.add(key);
        collect(option.value, shape);
      }
      shape.selects.set(el.value, cases);
    } else if (isTagElement(el)) {
      // Rich-text tags (`<code>…</code>`) are structural, not value args — do
      // not count the tag name as a placeholder, but recurse for nested args.
      collect(el.children, shape);
    }
    // literal + pound elements carry no argument or arm information.
  }
}

function icuShape(message: string): IcuShape {
  const shape: IcuShape = { args: new Set(), plurals: [], selects: new Map() };
  collect(parse(message), shape);
  return shape;
}

// Representative cardinal integers spanning every CLDR plural category reachable
// by plain (non-compact) integer selection. Bucketing these with
// `Intl.PluralRules(locale).select(n)` yields, per locale, exactly the
// categories that locale must handle — and gives each category several members,
// which is what makes an `=1`-only arm insufficient to cover Russian `one`
// (1, 21, 101…) while remaining sufficient for English/CJK, where 1 is the sole
// member of its category. (The compact-only `many` category of es/fr/it/pt is
// unreachable by plain integers, so those locales correctly require only
// one/other — no hand-maintained table needed.)
const PLURAL_SAMPLE = [0, 1, 2, 3, 5, 10, 11, 12, 21, 22, 25, 101, 102, 111, 1000] as const;

const CLDR_ORDER = ['zero', 'one', 'two', 'few', 'many', 'other'] as const;

/** Sampled integers grouped by the locale's plural category (non-empty buckets only). */
function categoryBuckets(locale: LocaleName): Map<string, number[]> {
  const pr = new Intl.PluralRules(locale);
  const buckets = new Map<string, number[]>();
  for (const n of PLURAL_SAMPLE) {
    const category = pr.select(n);
    const members = buckets.get(category) ?? [];
    members.push(n);
    buckets.set(category, members);
  }
  return buckets;
}

/**
 * Categories a locale must supply on every plural: the reachable buckets plus
 * the universal `other` terminator, in canonical CLDR order (used for titles).
 */
function requiredCategories(locale: LocaleName): string[] {
  const present = new Set(categoryBuckets(locale).keys());
  present.add('other');
  return CLDR_ORDER.filter((c) => present.has(c));
}

/** Split a plural's arm keys into keyword categories and exact `=n` selectors. */
function partitionArms(arms: string[]): { keywords: Set<string>; exact: Set<number> } {
  const keywords = new Set<string>();
  const exact = new Set<number>();
  for (const arm of arms) {
    if (arm.startsWith('=')) {
      const n = Number(arm.slice(1));
      if (Number.isInteger(n)) exact.add(n);
    } else {
      keywords.add(arm);
    }
  }
  return { keywords, exact };
}

/**
 * Coverage problems for a single plural construct, evaluated against `locale`'s
 * own CLDR plural rules. A reachable category is covered when its keyword arm is
 * present, or — only when every sampled member of that category carries an exact
 * `=n` arm — by those exact arms. `other` is always required as the terminator.
 */
function pluralCoverageProblems(locale: LocaleName, arms: string[]): string[] {
  const { keywords, exact } = partitionArms(arms);
  const problems: string[] = [];
  for (const [category, members] of categoryBuckets(locale)) {
    if (category === 'other') continue; // terminator, checked below
    if (keywords.has(category)) continue;
    const uncovered = members.filter((m) => !exact.has(m));
    if (uncovered.length) {
      problems.push(
        `missing \`${category}\` (no keyword arm; no exact arm for ${uncovered.join(', ')})`,
      );
    }
  }
  if (!keywords.has('other')) problems.push('no `other` arm');
  return problems;
}

function walkLeaves(obj: unknown, prefix = ''): Array<{ path: string; value: string }> {
  if (typeof obj === 'string') return [{ path: prefix, value: obj }];
  if (obj === null || typeof obj !== 'object') return [];
  const out: Array<{ path: string; value: string }> = [];
  for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
    out.push(...walkLeaves(v, prefix === '' ? k : `${prefix}.${k}`));
  }
  return out;
}

const enEntry = ALL_LOCALE_MESSAGES.find(([n]) => n === 'en');
if (!enEntry) throw new Error('en missing from ALL_LOCALE_MESSAGES');
const enShapeByPath = new Map<string, IcuShape>(
  walkLeaves(enEntry[1]).map((l) => [l.path, icuShape(l.value)]),
);

describe('i18n ICU parity — placeholder names match EN across all ten locales', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES) {
    if (name === 'en') continue;
    it(`${name}.json preserves every EN placeholder name byte-for-byte`, () => {
      const localeByPath = new Map<string, string>(
        walkLeaves(messages).map((l) => [l.path, l.value]),
      );
      const offenders: Array<{ path: string; missing: string[]; extra: string[] }> = [];
      for (const [path, enShape] of enShapeByPath) {
        const localeValue = localeByPath.get(path);
        if (localeValue === undefined) continue;
        const localeShape = icuShape(localeValue);
        const missing = [...enShape.args].filter((a) => !localeShape.args.has(a));
        const extra = [...localeShape.args].filter((a) => !enShape.args.has(a));
        if (missing.length || extra.length) offenders.push({ path, missing, extra });
      }
      expect(
        offenders,
        `${name}.json placeholder mismatch in ${offenders.length} leaf/leaves:\n  ${offenders
          .map(
            (o) => `${o.path} — missing: [${o.missing.join(', ')}] extra: [${o.extra.join(', ')}]`,
          )
          .join('\n  ')}`,
      ).toEqual([]);
    });
  }
});

describe('i18n plural-arm coverage — every plural supplies the categories its locale reaches + other', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES) {
    const required = requiredCategories(name);
    it(`${name}.json plural arms cover {${required.join(', ')}} for its cardinal rules`, () => {
      const offenders: Array<{ path: string; arg: string; problem: string }> = [];
      for (const { path, value } of walkLeaves(messages)) {
        for (const plural of icuShape(value).plurals) {
          for (const problem of pluralCoverageProblems(name, plural.arms)) {
            offenders.push({ path, arg: plural.arg, problem });
          }
        }
      }
      expect(
        offenders,
        `${name}.json plural-arm shortfall in ${offenders.length} construct(s):\n  ${offenders
          .map((o) => `${o.path} {${o.arg}, plural, …} — ${o.problem}`)
          .join('\n  ')}`,
      ).toEqual([]);
    });
  }
});

// Positive control: the coverage check must be locale-aware, not a blanket
// `=1 ⇒ one`. If this suite ever regresses to treating an explicit `=1` as the
// `one` keyword, the Russian case below stops failing and the guard is unsound.
describe('i18n plural-arm coverage self-test — the check is locale-aware', () => {
  it('flags a Russian plural whose `one` is spelled only as `=1` (21, 101 … fall through)', () => {
    // ru `one` covers 1, 21, 101 …; `=1` alone leaves 21 and 101 mis-bucketed,
    // so a =1/few/many/other arm set with no `one` keyword must be reported.
    const problems = pluralCoverageProblems('ru', ['=1', 'few', 'many', 'other']);
    expect(problems.some((p) => p.startsWith('missing `one`'))).toBe(true);
  });

  it('accepts that same arm set once a real `one` keyword is present', () => {
    expect(pluralCoverageProblems('ru', ['=1', 'one', 'few', 'many', 'other'])).toEqual([]);
  });

  it('accepts `=1` + `other` where 1 is the sole member of its category (zh)', () => {
    expect(pluralCoverageProblems('zh', ['=1', 'other'])).toEqual([]);
  });

  it('accepts `=1` + `other` for English (1 is the sole member of `one`)', () => {
    expect(pluralCoverageProblems('en', ['=1', 'other'])).toEqual([]);
  });

  it('still requires the `other` terminator on every plural', () => {
    expect(pluralCoverageProblems('en', ['one'])).toContain('no `other` arm');
  });
});

describe('i18n select-case parity — select constructs carry the same case set as EN', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES) {
    if (name === 'en') continue;
    it(`${name}.json preserves every EN select case set`, () => {
      const localeByPath = new Map<string, string>(
        walkLeaves(messages).map((l) => [l.path, l.value]),
      );
      const offenders: Array<{ path: string; arg: string; missing: string[]; extra: string[] }> =
        [];
      for (const [path, enShape] of enShapeByPath) {
        if (enShape.selects.size === 0) continue;
        const localeValue = localeByPath.get(path);
        if (localeValue === undefined) continue;
        const localeShape = icuShape(localeValue);
        for (const [arg, enCases] of enShape.selects) {
          const localeCases = localeShape.selects.get(arg) ?? new Set<string>();
          const missing = [...enCases].filter((c) => !localeCases.has(c));
          const extra = [...localeCases].filter((c) => !enCases.has(c));
          if (missing.length || extra.length) offenders.push({ path, arg, missing, extra });
        }
      }
      expect(
        offenders,
        `${name}.json select-case mismatch in ${offenders.length} construct(s):\n  ${offenders
          .map(
            (o) =>
              `${o.path} {${o.arg}, select, …} — missing: [${o.missing.join(', ')}] extra: [${o.extra.join(', ')}]`,
          )
          .join('\n  ')}`,
      ).toEqual([]);
    });
  }
});
