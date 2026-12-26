// Frozen-contract lock for the fingerprint projection. The same public-key hex
// MUST render the identical avatar here and on every other Label 309 surface, so
// `hueFromKey` and `cellMaskFromKey` are pinned to exact expected values
// (computed from the algorithm itself). If a refactor ever changes the hash or
// the mask, these break loudly — which is the point: the projection is a
// cross-surface correctness contract, not a style choice.

import { describe, expect, it } from 'vitest';

import { cellMaskFromKey, hueFromKey } from './fingerprint';

// Fixed inputs with their exact expected projection.
const VECTORS: ReadonlyArray<{
  readonly name: string;
  readonly hex: string;
  readonly hue: number;
  readonly mask: readonly boolean[];
}> = [
  {
    name: 'ed25519-example',
    hex: '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
    hue: 319,
    mask: [
      false,
      false,
      false,
      true,
      false,
      false,
      false,
      false,
      false,
      false,
      true,
      false,
      false,
      false,
      true,
    ],
  },
  {
    name: 'all-zero',
    hex: '0000000000000000000000000000000000000000000000000000000000000000',
    hue: 112,
    mask: [
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
    ],
  },
  {
    name: 'all-f',
    hex: 'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff',
    hue: 200,
    mask: [
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
      false,
    ],
  },
  {
    name: 'short-deadbeef',
    hex: 'deadbeef',
    hue: 288,
    mask: [
      false,
      false,
      false,
      false,
      true,
      false,
      true,
      true,
      true,
      true,
      true,
      true,
      false,
      true,
      false,
    ],
  },
];

describe('fingerprint projection (frozen)', () => {
  for (const v of VECTORS) {
    it(`pins hue + mask for ${v.name}`, () => {
      expect(hueFromKey(v.hex)).toBe(v.hue);
      expect(cellMaskFromKey(v.hex)).toEqual([...v.mask]);
    });
  }

  it('produces a 15-cell mask and an in-range hue for any input', () => {
    const hex = '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c';
    expect(cellMaskFromKey(hex)).toHaveLength(15);
    const hue = hueFromKey(hex);
    expect(hue).toBeGreaterThanOrEqual(0);
    expect(hue).toBeLessThan(360);
  });

  it('is deterministic: the same input yields identical output', () => {
    const hex = 'a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2';
    expect(hueFromKey(hex)).toBe(hueFromKey(hex));
    expect(cellMaskFromKey(hex)).toEqual(cellMaskFromKey(hex));
  });

  it('distinguishes different inputs', () => {
    const one = '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c';
    const two = '0000000000000000000000000000000000000000000000000000000000000000';
    // The two fixed vectors above already differ in hue (319 vs 112); assert the
    // projection separates them rather than collapsing to one avatar.
    expect(hueFromKey(one)).not.toBe(hueFromKey(two));
  });

  it('handles the empty string without throwing (all-off mask, hue 0)', () => {
    expect(hueFromKey('')).toBe(0);
    expect(cellMaskFromKey('')).toEqual(new Array(15).fill(false));
  });
});
