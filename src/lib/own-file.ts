// Whether a file of the user's own is one that something was published about.
//
// The core reads the file for both hashes that records of this app have. A content whose
// hashes are of other kinds only cannot be told from the file.

import type { AttachedFile } from '../stores/attached-files';

// A hash of a content. Without `alg`, the file it is from does not say how it was made.
export interface HashOfContent {
  readonly alg: string | null;
  readonly digestHex: string;
}

export type Likeness = 'same' | 'other' | 'unknown';

// Whether a hash of a file can be compared with one that was made by `alg`.
export function isKnownHash(alg: string): boolean {
  return alg === 'sha2-256' || alg === 'blake2b-256';
}

function hashesOf(file: AttachedFile, alg: string | null): (string | null)[] {
  if (alg === null) return [file.sha256Hex, file.blake2b256Hex];
  if (alg === 'sha2-256') return [file.sha256Hex];
  return alg === 'blake2b-256' ? [file.blake2b256Hex] : [];
}

// Whether `file`, which was read, is the content these are the hashes of.
function likenessTo(file: AttachedFile, hashes: readonly HashOfContent[]): Likeness {
  const known = hashes
    .map(({ alg, digestHex }) => ({ own: hashesOf(file, alg), digestHex }))
    .filter(({ own }) => own.length > 0);
  if (known.length === 0) return 'unknown';
  return known.every(({ own, digestHex }) => own.includes(digestHex)) ? 'same' : 'other';
}

export interface FoundFile {
  readonly likeness: Likeness;
  // Which of the contents it is, when it is one.
  readonly place: number | null;
}

// Look for `file` among the contents that something was published about.
export function findFile(
  file: AttachedFile,
  contents: readonly (readonly HashOfContent[])[],
): FoundFile {
  const found = contents.map((hashes) => likenessTo(file, hashes));
  const place = found.indexOf('same');
  if (place >= 0) return { likeness: 'same', place };
  // It is not among them only if it could be told from every one of them.
  return { likeness: found.includes('unknown') ? 'unknown' : 'other', place: null };
}
