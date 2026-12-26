import { describe, expect, it } from 'vitest';

import { formatBytes } from './format-bytes';

describe('a size', () => {
  it.each([
    ['0', '0 bytes'],
    ['1', '1 byte'],
    ['999', '999 bytes'],
    ['1000', '1 kB'],
    ['1500', '1.5 kB'],
    ['3000000', '3 MB'],
    ['2000000000', '2 GB'],
    ['5000000000000', '5,000 GB'],
    // More than a number of JavaScript can hold exactly.
    ['9007199254740993', '9,007,199.3 GB'],
  ])('of %s bytes is %s', (bytes, shown) => {
    expect(formatBytes(bytes, 'en')).toBe(shown);
  });

  it('is written as the language writes it, unit and all', () => {
    const shown = ['de', 'fr', 'ru'].map((locale) => formatBytes('1500000', locale));
    expect(new Set(shown).size).toBe(3);
    for (const one of shown) expect(one).toContain('1,5');
  });

  it.each(['', 'many', '-4096', '1.5'])('of %j is none', (bytes) => {
    expect(formatBytes(bytes, 'en')).toBe(formatBytes('0', 'en'));
  });
});
