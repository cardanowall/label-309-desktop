// What to say when something with the vault fails, for every surface that opens it or
// changes it. Only the code decides, never the message that came with it.

import type { IpcErrorCode } from '../bindings';

/** The key of the text in the `vault` namespace of the catalogue. */
export type VaultErrorKey =
  | 'wrongPassphrase'
  | 'passphraseRequired'
  | 'passphraseUnusable'
  | 'keychainUnavailable'
  | 'deviceKeyMissing'
  | 'vaultCorrupt'
  | 'newerFormat'
  | 'rollbackDetected'
  | 'revisionUnknown'
  | 'vaultFull'
  | 'changedOnDisk'
  | 'beingReplaced'
  | 'genericError';

const KEYS: Partial<Record<IpcErrorCode, VaultErrorKey>> = {
  'wrong-passphrase': 'wrongPassphrase',
  'passphrase-required': 'passphraseRequired',
  'passphrase-unusable': 'passphraseUnusable',
  'keychain-unavailable': 'keychainUnavailable',
  'device-key-missing': 'deviceKeyMissing',
  'vault-corrupt': 'vaultCorrupt',
  'vault-newer-format': 'newerFormat',
  'rollback-detected': 'rollbackDetected',
  'revision-unknown': 'revisionUnknown',
  'vault-full': 'vaultFull',
  // "Try again" would be wrong advice: every retry fails until the vault is locked and
  // unlocked, which loads the newer file.
  'vault-changed-on-disk': 'changedOnDisk',
  'being-replaced': 'beingReplaced',
};

export function vaultErrorKey(code: IpcErrorCode): VaultErrorKey {
  return KEYS[code] ?? 'genericError';
}
