// The scheme of an address, and the records that recipients of several schemes need.

import { describe, expect, it } from 'vitest';

import {
  classifyRecipient,
  groupByKem,
  looksLikeRecipient,
  type RecipientEntry,
} from './recipients';

describe('an address', () => {
  it('belongs to the scheme its prefix names, the longer prefix first', () => {
    expect(classifyRecipient('age1pqc1xyz')).toBe('mlkem768x25519');
    expect(classifyRecipient('  AGE1PQC1XYZ ')).toBe('mlkem768x25519');
    expect(classifyRecipient('age1xyz')).toBe('x25519');
    // What follows the prefix of a classical address may begin with any letters.
    expect(classifyRecipient('age1pqcxyz')).toBe('x25519');
    expect(classifyRecipient('not-an-address')).toBeNull();
    expect([looksLikeRecipient('nope'), looksLikeRecipient('age1xyz')]).toEqual([false, true]);
  });
});

const ofBoth: RecipientEntry = { id: 'a', classical: 'age1a', pqc: 'age1pqc1a', added: [] };
const classical: RecipientEntry = { id: 'b', classical: 'age1b', pqc: null, added: [] };
const pqc: RecipientEntry = { id: 'c', classical: null, pqc: 'age1pqc1c', added: [] };

describe('the records for some recipients', () => {
  it.each([
    ['nobody', [], 'mlkem768x25519', []],
    ['who has both', [ofBoth], 'mlkem768x25519', [['mlkem768x25519', ['age1pqc1a']]]],
    ['who has both', [ofBoth], 'x25519', [['x25519', ['age1a']]]],
    // One address is better than none, whatever is preferred.
    ['who has one', [classical], 'mlkem768x25519', [['x25519', ['age1b']]]],
    ['who has one', [pqc], 'x25519', [['mlkem768x25519', ['age1pqc1c']]]],
    // Who can be sealed to as the user prefers is, and the others do not weaken that.
    [
      'of several kinds',
      [classical, ofBoth],
      'mlkem768x25519',
      [
        ['mlkem768x25519', ['age1pqc1a']],
        ['x25519', ['age1b']],
      ],
    ],
    ['of several kinds', [classical, ofBoth], 'x25519', [['x25519', ['age1b', 'age1a']]]],
    // Two of them can have one address, and it is sealed to once.
    [
      'with one address',
      [classical, { ...ofBoth, classical: 'age1b' }],
      'x25519',
      [['x25519', ['age1b']]],
    ],
    [
      'of several kinds',
      [classical, ofBoth, pqc],
      'x25519',
      [
        ['mlkem768x25519', ['age1pqc1c']],
        ['x25519', ['age1b', 'age1a']],
      ],
    ],
  ] as const)('%s: %j, preferring %s', (_, recipients, preferred, records) => {
    const groups = groupByKem(recipients, preferred);
    expect(groups.map((group) => [group.kem, group.recipients])).toEqual(records);
  });
});
