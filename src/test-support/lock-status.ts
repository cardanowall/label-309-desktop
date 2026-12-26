// What the core says of the vault. `changes` and `locks` count up in the core; a test in
// which the order matters gives them itself.

import type { LockStatus_Serialize, UnlockMode, VaultStatusDto_Serialize } from '../bindings';

export function lockedStatus(overrides: Partial<LockStatus_Serialize> = {}): LockStatus_Serialize {
  return {
    unlocked: false,
    identity_count: 0,
    mode: null,
    is_lasting: true,
    changes: 0,
    locks: 0,
    ...overrides,
  };
}

export function openStatus(
  mode: UnlockMode,
  overrides: Partial<LockStatus_Serialize> = {},
): LockStatus_Serialize {
  return { ...lockedStatus(), unlocked: true, identity_count: 1, mode, changes: 1, ...overrides };
}

export const NO_VAULT: VaultStatusDto_Serialize = {
  exists: false,
  mode: null,
  unlocked: false,
  identity_count: 0,
  problem: null,
  changes: 0,
};

export function lockedVault(
  mode: UnlockMode | null,
  overrides: Partial<VaultStatusDto_Serialize> = {},
): VaultStatusDto_Serialize {
  return { ...NO_VAULT, exists: true, mode, identity_count: 1, ...overrides };
}

// What the core says when it locks after `known`.
export function lockedAfter(known: {
  readonly changes: number;
  readonly locks: number;
}): LockStatus_Serialize {
  return lockedStatus({ changes: known.changes + 1, locks: known.locks + 1 });
}
