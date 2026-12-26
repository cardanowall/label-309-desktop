// Contract tests for the shared block-time parse/format helpers.
//
// The load-bearing property is the CLAMP: a finite-but-out-of-range block time
// (a malformed or adversarial DTO) must never reach a `Date` that would throw a
// RangeError inside `Intl`/`toISOString`. `blockTimeSeconds` is the single choke
// point every surface (Explorer, Verify, Sent, record-detail, certificate) shares,
// so clamping there means `formatBlockTime` degrades to the "not anchored" dash
// instead of blanking the surface.

import { describe, expect, it } from 'vitest';

import { blockTimeSeconds, formatBlockTime } from './block-time';

// The largest representable block time: a JS `Date` holds abs(ms) ≤ 8.64e15, and
// every formatter multiplies seconds by 1000, so abs(seconds) ≤ 8.64e12.
const MAX_SECONDS = 8.64e12;
const LOCALE = 'en';

describe('blockTimeSeconds', () => {
  it('parses an in-range positive stamp to its numeric seconds', () => {
    // 2026-06-15T14:30:00Z ≈ 1_781_620_200s — a normal on-chain block time.
    expect(blockTimeSeconds('1781620200')).toBe(1_781_620_200);
  });

  it('accepts the exact upper bound and rejects one second past it', () => {
    expect(blockTimeSeconds(String(MAX_SECONDS))).toBe(MAX_SECONDS);
    expect(blockTimeSeconds(String(MAX_SECONDS + 1))).toBeNull();
  });

  it('rejects a wildly out-of-range value that would overflow Date', () => {
    // Sanity-check the hazard the clamp exists for: this second count overflows
    // the representable `Date` range, so a formatter fed it directly would throw.
    expect(() => new Date(1e15 * 1000).toISOString()).toThrow(RangeError);
    expect(blockTimeSeconds('1000000000000000')).toBeNull();
  });

  it('rejects absent, unparseable, and non-positive values', () => {
    expect(blockTimeSeconds(null)).toBeNull();
    expect(blockTimeSeconds('not-a-number')).toBeNull();
    expect(blockTimeSeconds('')).toBeNull();
    expect(blockTimeSeconds('0')).toBeNull();
    expect(blockTimeSeconds('-1')).toBeNull();
    expect(blockTimeSeconds('Infinity')).toBeNull();
    expect(blockTimeSeconds('NaN')).toBeNull();
  });
});

describe('formatBlockTime', () => {
  it('renders an in-range stamp in the active locale (not the not-anchored dash)', () => {
    const text = formatBlockTime('1781620200', LOCALE);
    expect(text).not.toBe('—');
    expect(text).toContain('2026');
  });

  it('returns the not-anchored dash — never throws — for an out-of-range stamp', () => {
    let text: string | undefined;
    expect(() => {
      text = formatBlockTime('1000000000000000', LOCALE);
    }).not.toThrow();
    expect(text).toBe('—');
  });

  it('returns the dash for an absent block time', () => {
    expect(formatBlockTime(null, LOCALE)).toBe('—');
  });
});
