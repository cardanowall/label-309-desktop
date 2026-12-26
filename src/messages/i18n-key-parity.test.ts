// Full key-set parity across all ten locales.
//
// Walks each locale's namespace tree, collects every key path, and asserts
// every locale carries exactly the same set as EN (the canonical key
// inventory) — no missing, no extra. Also asserts every leaf is a non-empty
// string, so a `""` / whitespace-only / non-string value can never sneak in.
// On failure the report names the EXACT offending paths per locale so a
// translator fix is cheap to locate.

import { describe, expect, it } from 'vitest';

import { ALL_LOCALE_MESSAGES, type LocaleName } from './_test-helpers';

function flatKeys(obj: unknown, prefix = ''): string[] {
  const out: string[] = [];
  if (obj !== null && typeof obj === 'object' && !Array.isArray(obj)) {
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      const path = prefix === '' ? k : `${prefix}.${k}`;
      if (v !== null && typeof v === 'object' && !Array.isArray(v)) {
        out.push(...flatKeys(v, path));
      } else {
        out.push(path);
      }
    }
  }
  return out;
}

function walkStringLeaves(obj: unknown, prefix = ''): Array<{ path: string; value: unknown }> {
  if (obj !== null && typeof obj === 'object' && !Array.isArray(obj)) {
    const acc: Array<{ path: string; value: unknown }> = [];
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      acc.push(...walkStringLeaves(v, prefix === '' ? k : `${prefix}.${k}`));
    }
    return acc;
  }
  return [{ path: prefix, value: obj }];
}

const enEntry = ALL_LOCALE_MESSAGES.find(([n]) => n === 'en');
if (!enEntry) throw new Error('en missing from ALL_LOCALE_MESSAGES');
const enKeys = flatKeys(enEntry[1]).sort();

describe('i18n key parity — every locale carries the EN key inventory', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES) {
    if (name === 'en') continue;
    it(`${name}.json has the same key paths as en.json (no missing / no extra)`, () => {
      const localeKeys = flatKeys(messages).sort();
      const missing = enKeys.filter((k) => !localeKeys.includes(k));
      const extra = localeKeys.filter((k) => !enKeys.includes(k));
      expect(
        missing,
        `${name}.json is MISSING ${missing.length} key path(s) present in en.json:\n  ${missing.join('\n  ')}`,
      ).toEqual([]);
      expect(
        extra,
        `${name}.json has ${extra.length} EXTRA key path(s) absent from en.json:\n  ${extra.join('\n  ')}`,
      ).toEqual([]);
    });
  }
});

describe('i18n leaf shape — every leaf is a non-empty string across all ten locales', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES as ReadonlyArray<
    [LocaleName, Record<string, unknown>]
  >) {
    it(`${name}.json has no empty / non-string leaves`, () => {
      const leaves = walkStringLeaves(messages);
      const offenders = leaves.filter(
        (l) => typeof l.value !== 'string' || (l.value as string).trim() === '',
      );
      expect(
        offenders,
        `${name}.json has ${offenders.length} empty or non-string leaf/leaves:\n  ${offenders
          .map((o) => `${o.path} = ${JSON.stringify(o.value)}`)
          .join('\n  ')}`,
      ).toEqual([]);
    });
  }
});
