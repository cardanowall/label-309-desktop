// Translation value-divergence guard.
//
// Asserts that each non-EN locale is genuinely translated: the share of leaves
// whose value is BYTE-IDENTICAL to en.json must stay below a small threshold,
// after subtracting an allowlist of strings that SHOULD be identical. The
// allowlist is an EXPLICIT, closed set of brand + tech tokens (plus path-scoped
// placeholders, pure-placeholder ICU templates, URLs, and single-glyph
// punctuation) — not a blanket "any short word" pass. High-salience UI labels
// (Inbox, Settings, Compose, Unlock, Sent, Verify, …) are therefore NOT
// forgiven: a locale that leaves them in English counts them toward the budget.
//
// Why this exists: key parity walks key SETS, not VALUES, so it passes happily
// on a locale file that is a verbatim clone of en.json. This suite is the
// value-side counterpart — it locks in the property that a translation is
// actually translated. A full clone leaves hundreds of multi-word prose
// sentences identical to EN (none of which the allowlist rules forgive), so its
// ratio blows far past the threshold.
//
// On failure the report names the locale, the offending count, the computed
// ratio, and the first offenders so the gap is actionable.

import { describe, expect, it } from 'vitest';

import { ALL_LOCALE_MESSAGES, type LocaleName } from './_test-helpers';

/**
 * Multi-token brand / standard strings that may legitimately be byte-identical
 * to EN. Kept SMALL and explicit — every entry costs one unit of clone-detection
 * sensitivity.
 */
const ALLOWED_VERBATIM = new Set<string>([
  // Product wordmark shown in the window chrome.
  'CardanoWall Desktop',
  // Standard + chain proper nouns.
  'Label 309',
  'BNB Smart Chain',
  // Hash-search result labels: an algorithm identifier plus the digest value —
  // no translatable prose surface.
  'SHA-256: {digest}',
  'BLAKE2b-256: {digest}',
  // age recipient address-format hints shown in the contacts inputs; the prefix
  // is a literal format example, identical in every language.
  'age1…',
  'age1pqc1…',
]);

/**
 * Single technical tokens — brand / chain proper nouns, algorithm identifiers,
 * wire-format vocabulary, units and protocol schemes — that target languages
 * routinely keep verbatim. This is an EXPLICIT, closed set, deliberately NOT a
 * blanket "any short word" pass: high-salience UI labels (Inbox, Settings,
 * Compose, Unlock, Sent, Verify, …) are intentionally absent, so a locale that
 * leaves them in English counts them as verbatim and trips the threshold.
 */
const ALLOWED_TECH_TOKENS = new Set<string>([
  // Brand / chain proper nouns.
  'CardanoWall',
  'Cardano',
  'Arweave',
  // Signature / KEM / AEAD / hash algorithm identifiers.
  'Ed25519',
  'X25519',
  'X-Wing',
  'ML-KEM-768',
  'SHA-256',
  'BLAKE2b-256',
  'AEAD',
  'KEM',
  // Wire-format + envelope vocabulary.
  'CBOR',
  'COSE',
  'Merkle',
  'age',
  'L309-SEED',
  // Crypto / security field labels kept verbatim across languages.
  'Passphrase',
  'Seed',
  'Nonce',
  'Hashes',
  // Units, identifiers, formats, and URI schemes.
  'ADA',
  'USD',
  'UUID',
  'URL',
  'URI',
  'PDF',
  'hex',
  'tx',
  'ar://',
  'ipfs://',
]);

/**
 * Path-scoped exemptions: an EN value that is an intentional non-prose
 * placeholder (a currency word plus an em-dash) at a KNOWN path. Pinned to the
 * path so the exemption cannot leak to an unrelated leaf that happens to share
 * the string.
 */
const ALLOWED_VERBATIM_PATHS = new Map<string, string>([
  ['chrome.balancePlaceholder', 'Balance —'],
  ['providers.balanceUnknown', 'Balance —'],
  // The record-preview version chip is a standard-version identifier, and the
  // size/budget values are pure "{n} KB" unit strings, so all three stay
  // byte-identical across languages by design.
  ['compose.summaryVersionChip', 'label 309 v1'],
  ['compose.summaryOnChainSizeValue', '{kb} KB'],
  ['compose.summaryBudgetValue', '{used} / {max} KB'],
]);

/**
 * Returns true when a leaf is allowed to be byte-identical to EN — i.e. it
 * should NOT count against the divergence budget.
 *
 *   1. Path-scoped placeholder exemption (map above).
 *   2. Exact multi-token brand / tech-label match, or single technical token
 *      from the explicit closed sets above.
 *   3. URL, absolute path, or cardanowall.com reference.
 *   4. ICU template with no translatable surface: after stripping every `{…}`
 *      block, only punctuation / digits / whitespace / `%` remain (e.g.
 *      `{total}`, `{network}`, `{count} / {max}` — but `via {path}` is NOT
 *      allowed, `via` is a word).
 *   5. A short run (≤ 3) of pure punctuation / symbol glyphs.
 */
function isAllowedVerbatim(path: string, value: string): boolean {
  if (ALLOWED_VERBATIM_PATHS.get(path) === value) return true;

  if (ALLOWED_VERBATIM.has(value)) return true;
  if (ALLOWED_TECH_TOKENS.has(value)) return true;

  if (/^https?:\/\//.test(value)) return true;
  if (/^\//.test(value)) return true;
  if (/^cardanowall\.com(\/|$)/.test(value)) return true;

  if (value.includes('{')) {
    const stripped = value.replace(/\{[^}]*\}/g, '');
    if (/^[\s\d.,!?:%/\-—…]*$/.test(stripped)) return true;
  }

  if (/^[\s\p{P}\p{S}]{1,3}$/u.test(value)) return true;

  return false;
}

function flatten(obj: unknown, prefix = ''): Array<[string, string]> {
  const out: Array<[string, string]> = [];
  if (obj !== null && typeof obj === 'object' && !Array.isArray(obj)) {
    for (const [k, v] of Object.entries(obj as Record<string, unknown>)) {
      const path = prefix === '' ? k : `${prefix}.${k}`;
      if (v !== null && typeof v === 'object' && !Array.isArray(v)) {
        out.push(...flatten(v, path));
      } else if (typeof v === 'string') {
        out.push([path, v]);
      }
    }
  }
  return out;
}

interface DivergenceStats {
  total: number;
  verbatim: number;
  allowedVerbatim: number;
  unallowedVerbatim: number;
  ratio: number;
  offenders: Array<{ path: string; value: string }>;
}

function computeDivergence(
  enFlat: ReadonlyArray<[string, string]>,
  localeFlat: ReadonlyArray<[string, string]>,
): DivergenceStats {
  const localeMap = new Map(localeFlat);
  let verbatim = 0;
  let allowed = 0;
  const offenders: Array<{ path: string; value: string }> = [];
  for (const [path, enValue] of enFlat) {
    if (localeMap.get(path) === enValue) {
      verbatim += 1;
      if (isAllowedVerbatim(path, enValue)) allowed += 1;
      else offenders.push({ path, value: enValue });
    }
  }
  const unallowed = verbatim - allowed;
  return {
    total: enFlat.length,
    verbatim,
    allowedVerbatim: allowed,
    unallowedVerbatim: unallowed,
    ratio: unallowed / enFlat.length,
    offenders,
  };
}

// Maximum share of byte-identical-to-EN leaves (after allowlist subtraction).
// 3% leaves room for the handful of tech labels and short words a language
// legitimately shares with English, without re-admitting the whole-file-clone
// state this guard exists to catch.
const MAX_VERBATIM_RATIO = 0.03;

const enEntry = ALL_LOCALE_MESSAGES.find(([n]) => n === 'en');
if (!enEntry) throw new Error('en missing from ALL_LOCALE_MESSAGES');
const enFlat = flatten(enEntry[1]);

const nonEnLocales = ALL_LOCALE_MESSAGES.filter(([n]) => n !== 'en') as ReadonlyArray<
  [Exclude<LocaleName, 'en'>, Record<string, unknown>]
>;

describe('i18n value divergence — non-EN locales are actually translated', () => {
  for (const [name, messages] of nonEnLocales) {
    it(`${name}.json: verbatim-EN ratio (after allowlist) is below ${(MAX_VERBATIM_RATIO * 100).toFixed(0)}%`, () => {
      const stats = computeDivergence(enFlat, flatten(messages));
      const ratioPct = (stats.ratio * 100).toFixed(2);
      const summary =
        `${name}: ${stats.unallowedVerbatim} unallowed verbatim / ${stats.total} keys = ${ratioPct}% ` +
        `(raw verbatim: ${stats.verbatim}, allowlisted: ${stats.allowedVerbatim}, ` +
        `threshold: ${(MAX_VERBATIM_RATIO * 100).toFixed(0)}%)`;

      const detail =
        stats.ratio >= MAX_VERBATIM_RATIO
          ? `\n${summary}\nFirst offenders:\n  ${stats.offenders
              .slice(0, 20)
              .map((o) => `${o.path} = ${JSON.stringify(o.value)}`)
              .join('\n  ')}`
          : summary;

      expect(stats.ratio, detail).toBeLessThan(MAX_VERBATIM_RATIO);
    });
  }
});
