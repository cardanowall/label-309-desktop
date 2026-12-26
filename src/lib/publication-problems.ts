// What to say when a publication does not go on. Only the code decides, never the message
// that came with it.

import type { IpcErrorCode } from '../bindings';

// The branch of the text `publication.problem`.
const PROBLEMS: Partial<Record<IpcErrorCode, string>> = {
  'insufficient-funds': 'insufficientFunds',
  'account-in-arrears': 'accountInArrears',
  'key-rejected': 'keyRejected',
  'no-active-provider': 'noProvider',
  'provider-unreachable': 'unreachable',
  'rate-limited': 'busy',
  'quote-unavailable': 'noPrice',
  'quote-rejected': 'noValidPrice',
  'price-changed': 'priceChanged',
  'upload-failed': 'uploadFailed',
  'storage-rejected': 'storageRejected',
  'storage-unavailable': 'storageUnavailable',
  'file-unavailable': 'fileMissing',
  'file-changed': 'fileChanged',
  'disk-failed': 'diskFailed',
  'publish-rejected': 'refused',
  'invalid-params': 'refused',
  'record-too-large': 'refused',
  'sealed-copy-lost': 'sealedCopyLost',
  'already-under-way': 'underWay',
  'record-damaged': 'damaged',
  'network-changed': 'anotherNetwork',
  'account-changed': 'anotherAccount',
  'keychain-unavailable': 'keychain',
  'passphrase-required': 'passphraseNeeded',
  'wrong-passphrase': 'wrongPassphrase',
  'passphrase-unusable': 'passphraseUnusable',
  'no-vault': 'noIdentity',
  'mixed-kem': 'mixedKem',
  locked: 'locked',
  'being-replaced': 'beingReplaced',
  cancelled: 'cancelled',
};

export function publicationProblem(code: IpcErrorCode): string {
  return PROBLEMS[code] ?? 'other';
}

// Whether what stopped it is put in order in the settings of the gateway. A gateway that
// changed its network is not: another one would be another account.
const AT_THE_GATEWAY: readonly IpcErrorCode[] = [
  'key-rejected',
  'no-active-provider',
  'account-changed',
];

export function isPutInOrderInSettings(code: IpcErrorCode): boolean {
  return AT_THE_GATEWAY.includes(code);
}
