import { describe, expect, it } from 'vitest';

import { findFile, type HashOfContent } from './own-file';
import type { AttachedFile } from '../stores/attached-files';

const SHA = '5a'.repeat(32);
const BLAKE = 'b2'.repeat(32);
const OTHER = '00'.repeat(32);

const file: AttachedFile = {
  id: 1,
  name: 'a.pdf',
  folder: '',
  status: 'done',
  size: '3',
  sha256Hex: SHA,
  blake2b256Hex: BLAKE,
  reading: 1,
};

const sha = (digestHex: string): HashOfContent => ({ alg: 'sha2-256', digestHex });
const blake = (digestHex: string): HashOfContent => ({ alg: 'blake2b-256', digestHex });

describe('findFile', () => {
  it('finds the content the file is, by either hash', () => {
    expect(findFile(file, [[sha(OTHER)], [sha(SHA)]])).toEqual({ likeness: 'same', place: 1 });
    expect(findFile(file, [[blake(BLAKE)]])).toEqual({ likeness: 'same', place: 0 });
    // A hash of one kind is never compared with one of another.
    expect(findFile(file, [[blake(SHA)]]).likeness).toBe('other');
  });

  it('does not take a content for the file when only one of its hashes agrees', () => {
    expect(findFile(file, [[sha(SHA), blake(OTHER)]]).likeness).toBe('other');
  });

  it('goes by the hashes it can tell, whatever others there are', () => {
    const unknown = { alg: 'sha3-512', digestHex: OTHER };
    expect(findFile(file, [[unknown, sha(SHA)]]).likeness).toBe('same');
    expect(findFile(file, [[unknown]]).likeness).toBe('unknown');
    // It could be the one that cannot be told.
    expect(findFile(file, [[sha(OTHER)], [unknown]]).likeness).toBe('unknown');
  });

  it('tries both hashes where nobody says which it is', () => {
    expect(findFile(file, [[{ alg: null, digestHex: BLAKE }]]).likeness).toBe('same');
    expect(findFile(file, [[{ alg: null, digestHex: OTHER }]]).likeness).toBe('other');
  });
});
