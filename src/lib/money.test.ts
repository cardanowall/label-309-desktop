import { describe, expect, it } from 'vitest';

import {
  apportionUsdBreakdownMicros,
  formatUsdBreakdownMicros,
  formatUsdMicros,
  isBelow,
} from './money';

describe('formatUsdMicros', () => {
  it('renders micro-USD as $X.XX rounded to the nearest cent', () => {
    // The bug this guards: the composer used to print a quote's `amount`
    // (micro-USD, e.g. "49293") verbatim as "49293 USD" instead of "$0.05".
    // Locale pinned so the currency conventions are deterministic.
    expect(formatUsdMicros('49293', 'en-US')).toBe('$0.05'); // 0.049293 → 5¢
    expect(formatUsdMicros('0', 'en-US')).toBe('$0.00');
    expect(formatUsdMicros('1000000', 'en-US')).toBe('$1.00');
    expect(formatUsdMicros('9833492', 'en-US')).toBe('$9.83');
    expect(formatUsdMicros('1234500', 'en-US')).toBe('$1.23'); // 1.2345 → 1.23 (round down)
    expect(formatUsdMicros('1235000', 'en-US')).toBe('$1.24'); // 1.235 → 1.24 (round half up)
  });

  it('carries a cents round-up into the dollars', () => {
    // 0.999_999 rounds to 1.00, not 0.100.
    expect(formatUsdMicros('999999', 'en-US')).toBe('$1.00');
  });

  it('handles negative amounts (a refund/adjustment display)', () => {
    expect(formatUsdMicros('-2500000', 'en-US')).toBe('-$2.50');
  });

  it('formats with the active locale grouping and decimal separators', () => {
    // Same amount, two locales: en groups with a comma and a dot decimal; de
    // groups with a dot and a comma decimal. Proof the format is locale-driven,
    // not hardcoded. (The de symbol spacing uses a non-breaking space, so assert
    // on the separators rather than the whole string.)
    const en = formatUsdMicros('1234567890', 'en-US');
    const de = formatUsdMicros('1234567890', 'de-DE');
    expect(en).toBe('$1,234.57');
    expect(de).not.toBe(en);
    expect(de).toContain('1.234'); // dot as the grouping separator
    expect(de).toContain(',57'); // comma as the decimal separator
  });

  it('returns a malformed value unchanged rather than throwing', () => {
    expect(formatUsdMicros('not-a-number', 'en-US')).toBe('not-a-number');
  });
});

describe('formatUsdBreakdownMicros', () => {
  it('never shows an amount that is not zero as nothing', () => {
    expect(formatUsdBreakdownMicros('1', 'en-US')).toBe('$0.000001');
    expect(formatUsdBreakdownMicros('-49', 'en-US')).toBe('-$0.000049');
    expect(formatUsdBreakdownMicros('50', 'en-US')).toBe('$0.0001');
    expect(formatUsdBreakdownMicros('0', 'en-US')).toBe('$0.0000');
  });

  it('renders micro-USD as $X.XXXX rounded to the nearest ten-thousandth of a dollar', () => {
    // Breakdown rows show four decimals so network + storage + service visibly
    // reconciles with the total; a sub-cent component never collapses to $0.00.
    expect(formatUsdBreakdownMicros('28500', 'en-US')).toBe('$0.0285'); // 0.0285
    expect(formatUsdBreakdownMicros('0', 'en-US')).toBe('$0.0000');
    expect(formatUsdBreakdownMicros('170000', 'en-US')).toBe('$0.1700');
    expect(formatUsdBreakdownMicros('1230000', 'en-US')).toBe('$1.2300');
    expect(formatUsdBreakdownMicros('50000', 'en-US')).toBe('$0.0500');
    // Rounding is to the nearest ten-thousandth (half up): 0.02855 → 0.0286.
    expect(formatUsdBreakdownMicros('28550', 'en-US')).toBe('$0.0286');
  });

  it('returns a malformed value unchanged rather than throwing', () => {
    expect(formatUsdBreakdownMicros('not-a-number', 'en-US')).toBe('not-a-number');
  });
});

describe('apportionUsdBreakdownMicros', () => {
  it('displayed parts sum exactly to the displayed total on a residual case', () => {
    // Independent rounding shows 170049 + 30049 + 12049 as
    // $0.1700 + $0.0300 + $0.0120 = $0.2120 while the exact 212147 total shows
    // $0.2121, which reads as broken arithmetic. Apportioning hands the rounding
    // residue to the largest remainder (a three-way tie here, so the first
    // part), making the column reconcile digit for digit.
    const result = apportionUsdBreakdownMicros('212147', ['170049', '30049', '12049']);
    expect(result).not.toBeNull();
    expect(result!.total).toBe('212100');
    expect(result!.parts).toEqual(['170100', '30000', '12000']);
    // The formatted strings visibly reconcile.
    expect(result!.parts.map((p) => formatUsdBreakdownMicros(p, 'en-US'))).toEqual([
      '$0.1701',
      '$0.0300',
      '$0.0120',
    ]);
    expect(formatUsdBreakdownMicros(result!.total, 'en-US')).toBe('$0.2121');
    // The displayed parts sum to the displayed total exactly (BigInt check).
    const sum = result!.parts.reduce((acc, p) => acc + BigInt(p), 0n);
    expect(sum).toBe(BigInt(result!.total));
  });

  it('never makes nothing of what costs something', () => {
    // Too little for the last digit, a part stays what it is, and the others still add up
    // to the total.
    expect(apportionUsdBreakdownMicros('120010', ['100000', '10', '20000'])).toEqual({
      total: '120000',
      parts: ['100000', '10', '20000'],
    });
    expect(apportionUsdBreakdownMicros('40', ['30', '10', '0'])).toEqual({
      total: '40',
      parts: ['30', '10', '0'],
    });
    // The residue unit lands on the first of the tied parts.
    expect(apportionUsdBreakdownMicros('147', ['49', '49', '49'])).toEqual({
      total: '100',
      parts: ['100', '49', '49'],
    });
  });

  it('is the identity for values already on the display grid', () => {
    const result = apportionUsdBreakdownMicros('1500000', ['1200000', '300000']);
    expect(result).not.toBeNull();
    expect(result!.total).toBe('1500000');
    expect(result!.parts).toEqual(['1200000', '300000']);
  });

  it('refuses a set whose parts do not sum to the total within rounding residue', () => {
    // A genuinely inconsistent set (parts sum to far more than the total) must
    // NOT be redistributed into fabricated reconciled numbers.
    expect(apportionUsdBreakdownMicros('120000', ['170000', '1230000', '50000'])).toBeNull();
    // The same refusal when the gap is small but still a whole display unit:
    // three zero parts cannot compose a 100-micro total, and apportioning would
    // fabricate a $0.0001 first component out of nothing.
    expect(apportionUsdBreakdownMicros('100', ['0', '0', '0'])).toBeNull();
    expect(apportionUsdBreakdownMicros('0', ['100'])).toBeNull();
  });

  it('tolerates a sub-display-unit gap between a snapped total and raw parts', () => {
    // The quote panel apportions a record's RAW breakdown against that record's
    // display-snapped amount (here 400, snapped up from the parts' exact 350
    // sum), so a gap under one display unit is legitimate and must reconcile
    // rather than refuse.
    const result = apportionUsdBreakdownMicros('400', ['116', '117', '117']);
    expect(result).not.toBeNull();
    expect(result!.total).toBe('400');
    const sum = result!.parts.reduce((acc, p) => acc + BigInt(p), 0n);
    expect(sum).toBe(400n);
  });

  it('refuses malformed or negative inputs', () => {
    expect(apportionUsdBreakdownMicros('not-a-number', ['1'])).toBeNull();
    expect(apportionUsdBreakdownMicros('100', ['bad'])).toBeNull();
    expect(apportionUsdBreakdownMicros('-100', ['0'])).toBeNull();
    expect(apportionUsdBreakdownMicros('100', ['-100'])).toBeNull();
  });
});

describe('isBelow', () => {
  it('compares two micro-USD strings exactly (no float divide)', () => {
    // The affordability bug this guards: comparing a $9.83 balance against a
    // micro-USD cost parsed as dollars always read "insufficient".
    expect(isBelow('9833492', '49293')).toBe(false); // $9.83 covers $0.05
    expect(isBelow('49293', '9833492')).toBe(true); // $0.05 cannot cover $9.83
    expect(isBelow('100', '100')).toBe(false); // equal is not below
  });

  it('is exact at integer boundaries beyond JS safe-integer range', () => {
    // BigInt keeps the comparison exact where Number would round.
    expect(isBelow('9007199254740993', '9007199254740994')).toBe(true);
  });

  it('fails open (not insufficient) on a malformed value', () => {
    expect(isBelow('bad', '100')).toBe(false);
  });
});
