// Signatures of minisign, as the app checks them, with nothing but what Node.js has itself.
//
// Whoever has the key of a channel can replace the app of every user of it. So the job that has
// it installs nothing and runs no code but this folder's. The keys are those that
// `pnpm tauri signer generate` writes: a minisign file, once more in base64.

import {
  createHash,
  createPrivateKey,
  createPublicKey,
  scryptSync,
  sign,
  verify,
  type KeyObject,
} from 'node:crypto';

const digest = (bytes: Uint8Array): Buffer => createHash('blake2b512').update(bytes).digest();

// What `text` stands for, if it is base64 as the app takes it: whole, and in its one form.
function decoded(text: string): Buffer | null {
  const bytes = Buffer.from(text, 'base64');
  return bytes.length > 0 && bytes.toString('base64') === text ? bytes : null;
}
const linesOf = (file: string): string[] => decoded(file)?.toString('utf8').split('\n') ?? [];

export interface PublicKey {
  // The number that a signature names its key by.
  readonly id: Buffer;
  readonly key: KeyObject;
}

export function publicKey(file: string): PublicKey | null {
  const bytes = decoded(linesOf(file)[1] ?? '');
  if (bytes?.length !== 42 || bytes.toString('latin1', 0, 2) !== 'Ed') return null;
  const x = bytes.subarray(10).toString('base64url');
  const key = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x }, format: 'jwk' });
  return { id: bytes.subarray(2, 10), key };
}

// What the signature of `bytes` says of them, or what is wrong with it.
export function comment(
  bytes: Uint8Array,
  signature: string,
  of: PublicKey,
): { readonly said: string } | { readonly flaw: string } {
  const [, first = '', second = '', third = ''] = linesOf(signature);
  const box = decoded(first);
  const over = decoded(third);
  const said = second.replace(/^trusted comment: /, '');
  if (box?.length !== 74 || over?.length !== 64 || said === second)
    return { flaw: 'is not signed' };
  if (!box.subarray(2, 10).equals(of.id)) return { flaw: 'is signed with another key' };
  if (box.toString('latin1', 0, 2) !== 'ED') {
    return { flaw: 'is signed in a way the app does not take' };
  }
  const ofBytes = box.subarray(10);
  if (!verify(null, digest(bytes), of.key, ofBytes)) return { flaw: 'is not what was signed' };
  const both = Buffer.concat([ofBytes, Buffer.from(said, 'utf8')]);
  return verify(null, both, of.key, over) ? { said } : { flaw: 'has a forged comment' };
}

export interface PrivateKey {
  isOf(pubkey: string): boolean;
  // The signature of `bytes`, which says `said` of them.
  sign(bytes: Uint8Array, said: string): string;
}

// The work that the password of a key takes: what minisign and the Tauri CLI choose.
const OPERATIONS = 1_048_576n;
const MEMORY = 33_554_432n;
const WORK = { N: 2 ** 15, r: 8, p: 1, maxmem: 2 ** 26 };

export function privateKey(file: string, password: string): PrivateKey {
  const bytes = decoded(linesOf(file.trim())[1] ?? '');
  const isOne =
    bytes?.length === 158 &&
    bytes.toString('latin1', 0, 6) === 'EdScB2' &&
    bytes.readBigUInt64LE(38) === OPERATIONS &&
    bytes.readBigUInt64LE(46) === MEMORY;
  if (!isOne) throw new Error('this is not a private key of the Tauri CLI with a password');
  const stream = scryptSync(password, bytes.subarray(6, 38), 104, WORK);
  const open = Buffer.from(bytes.subarray(54).map((byte, i) => byte ^ stream[i]!));
  const [id, seed, half] = [open.subarray(0, 8), open.subarray(8, 40), open.subarray(40, 72)];
  // The one form of a private key of Ed25519, up to the key itself.
  const start = Buffer.from('302e020100300506032b657004220420', 'hex');
  const key = createPrivateKey({
    key: Buffer.concat([start, seed]),
    format: 'der',
    type: 'pkcs8',
  });
  const x = createPublicKey(key).export({ format: 'jwk' }).x ?? '';
  if (!Buffer.from(x, 'base64url').equals(half)) throw new Error('the password is not of this key');

  return {
    isOf(pubkey) {
      const it = publicKey(pubkey);
      return it !== null && it.id.equals(id) && it.key.equals(createPublicKey(key));
    },
    sign(what, said) {
      const ofBytes = sign(null, digest(what), key);
      const over = sign(null, Buffer.concat([ofBytes, Buffer.from(said, 'utf8')]), key);
      const box = Buffer.concat([Buffer.from('ED'), id, ofBytes]);
      const lines = [
        'untrusted comment: signature of an update',
        box.toString('base64'),
        `trusted comment: ${said}`,
        over.toString('base64'),
        '',
      ];
      return Buffer.from(lines.join('\n')).toString('base64');
    },
  };
}
