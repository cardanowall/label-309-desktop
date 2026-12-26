// What opens a vault: a passphrase, the keychain of this device, or either of the two.

import type { UnlockMode } from '../bindings';

export function opensWithPassphrase(mode: UnlockMode | null): boolean {
  return mode === 'passphrase' || mode === 'both';
}

export function opensWithKeychain(mode: UnlockMode | null): boolean {
  return mode === 'keychain' || mode === 'both';
}
