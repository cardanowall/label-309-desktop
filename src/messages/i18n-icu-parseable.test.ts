// Every leaf in every locale must be a valid ICU message.
//
// Each leaf is fed to the ICU message-format parser with the same strictness
// the runtime formatter applies (`requiresOtherClause: true`, and the default
// `ignoreTag: false` so rich-text `<tag>…</tag>` pairs must balance). A leaf
// that fails to parse — an unbalanced brace, a stray `<` read as an unclosed
// XML tag, a plural/select without an `other` arm — would throw at render time
// in the app; catching it here turns that runtime crash into a build failure.
//
// This is deliberately distinct from the placeholder-parity suite: parity
// compares argument NAMES across locales and passes happily on a message that
// is consistently malformed in every locale. This suite is the one that catches
// "consistently malformed". The report names the locale, key, and parser error.

import { parse } from '@formatjs/icu-messageformat-parser';
import { describe, expect, it } from 'vitest';

import { ALL_LOCALE_MESSAGES, type LocaleName } from './_test-helpers';

function walkLeaves(obj: unknown, prefix = ''): Array<{ path: string; value: string }> {
  if (typeof obj === 'string') return [{ path: prefix, value: obj }];
  if (obj === null || typeof obj !== 'object') return [];
  const out: Array<{ path: string; value: string }> = [];
  for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
    out.push(...walkLeaves(v, prefix === '' ? k : `${prefix}.${k}`));
  }
  return out;
}

describe('i18n ICU parseability — every leaf in every locale parses as valid ICU', () => {
  for (const [name, messages] of ALL_LOCALE_MESSAGES as ReadonlyArray<
    [LocaleName, Record<string, unknown>]
  >) {
    it(`${name}.json: no leaf fails ICU parsing`, () => {
      const invalid: Array<{ path: string; message: string }> = [];
      for (const { path, value } of walkLeaves(messages)) {
        try {
          parse(value, { requiresOtherClause: true });
        } catch (err) {
          invalid.push({ path, message: (err as Error).message.split('\n')[0] ?? String(err) });
        }
      }
      expect(
        invalid,
        `${name}.json has ${invalid.length} leaf/leaves that failed ICU parsing:\n  ${invalid
          .map((f) => `${f.path} — ${f.message}`)
          .join('\n  ')}`,
      ).toEqual([]);
    });
  }
});
