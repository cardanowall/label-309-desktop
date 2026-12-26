import { describe, expect, it } from 'vitest';

import { formatRowTime } from './row-time';

const NOW = new Date(2026, 11, 26, 15, 0);
const at = (...parts: [number, number, number, number, number]): string =>
  String(new Date(...parts).getTime() / 1000);

describe('formatRowTime', () => {
  it('says less the nearer it is', () => {
    expect(formatRowTime(at(2026, 11, 26, 9, 5), 'en-GB', NOW)).toBe('09:05');
    expect(formatRowTime(at(2026, 11, 25, 9, 5), 'en-GB', NOW)).toBe('25 Dec');
    expect(formatRowTime(at(2025, 11, 26, 9, 5), 'en-GB', NOW)).toBe('26/12/25');
  });

  it('says nothing of a record that has no time yet, or one that cannot be a time', () => {
    expect(formatRowTime(null, 'en-GB', NOW)).toBeNull();
    expect(formatRowTime('99999999999999999', 'en-GB', NOW)).toBeNull();
  });
});
