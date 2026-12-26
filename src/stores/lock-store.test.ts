// The lock store against a core that the test plays: what it shows after an answer, what
// after the core has spoken by itself, and which of the two wins.

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { LockStatus_Serialize, VaultStatusDto_Serialize } from '../bindings';
import { answer, callsOf, deferred, listenerCount, playCore, say } from '../test-support/core';
import {
  lockedAfter,
  lockedStatus,
  lockedVault,
  NO_VAULT,
  openStatus,
} from '../test-support/lock-status';
import { selectSensitiveDisabled, useLockStore } from './lock-store';

const LOCKED = lockedStatus();
const UNLOCKED = openStatus('both', { identity_count: 3 });
const VAULT = lockedVault('both', { identity_count: 3 });
const PASSPHRASE = 'correct horse battery staple';

const store = () => useLockStore.getState();
const refuse = (code: string) => () => {
  throw { code, message: 'x' };
};

// Follow the core until it has answered all that is asked at the start.
async function followed(): Promise<() => void> {
  const stop = store().follow();
  await vi.waitFor(() => {
    expect(store()).toMatchObject({ hydrated: true, autoUnlocking: false });
    expect(callsOf('vault_status').length).toBeGreaterThan(0);
  });
  // What follows the last answer takes no time.
  await new Promise((resolve) => setTimeout(resolve));
  return stop;
}

beforeEach(() => {
  playCore({
    lock_status: () => LOCKED,
    vault_status: () => NO_VAULT,
  });
  useLockStore.setState(useLockStore.getInitialState(), true);
});

describe('following the core', () => {
  it('is locked until the core says otherwise', () => {
    expect(store().hydrated).toBe(false);
    expect(selectSensitiveDisabled(store())).toBe(true);
  });

  it('shows what the core answers first, and all that it says later', async () => {
    await followed();
    expect(store()).toMatchObject({ hydrated: true, unlocked: false, mode: null });

    say('lock-state-changed', UNLOCKED);
    expect(store()).toMatchObject({ unlocked: true, identityCount: 3, mode: 'both' });
    expect(selectSensitiveDisabled(store())).toBe(false);

    say('lock-state-changed', lockedAfter(store()));
    expect(store()).toMatchObject({ unlocked: false, identityCount: 0, mode: null });
  });

  it('shows the later of two states, whichever arrives first', async () => {
    await followed();
    const locked = lockedAfter(UNLOCKED);
    say('lock-state-changed', locked);
    say('lock-state-changed', UNLOCKED);
    expect(store()).toMatchObject({ unlocked: false, locks: 1 });
  });

  it('looks at the vault again after every change', async () => {
    await followed();
    answer({ vault_status: () => lockedVault('keychain', { changes: 1 }) });
    say('lock-state-changed', lockedAfter(store()));
    await vi.waitFor(() => expect(store().vaultStatus?.mode).toBe('keychain'));
  });

  it('prefers what the core said meanwhile to the answer that was asked for before', async () => {
    const first = deferred<LockStatus_Serialize>();
    answer({ lock_status: () => first.promise });
    const starting = followed();
    await vi.waitFor(() => expect(callsOf('lock_status')).toHaveLength(1));

    say('lock-state-changed', UNLOCKED);
    first.resolve(LOCKED);
    await starting;

    expect(store().unlocked).toBe(true);
  });

  it('is locked, and not waiting, when the core gives no answer', async () => {
    answer({ lock_status: refuse('internal') });
    await followed();
    expect(store()).toMatchObject({ hydrated: true, unlocked: false });
  });

  it('knows of a lock that it did not hear of', async () => {
    await followed();
    say('lock-state-changed', openStatus('both', { changes: 3, locks: 1 }));
    expect(store()).toMatchObject({ unlocked: true, locks: 1 });
  });

  it('hears nothing any more once it was stopped', async () => {
    const stop = store().follow();
    // Also when it is stopped before the core can be heard at all.
    stop();
    await vi.waitFor(() => expect(listenerCount()).toBe(0));
    expect(callsOf('lock_status')).toHaveLength(0);
  });
});

describe('opening the vault', () => {
  it('is open when the command ends, and has looked at the vault again', async () => {
    answer({
      unlock_passphrase: () => UNLOCKED,
      vault_status: () => ({ ...VAULT, unlocked: true, changes: 1 }),
    });

    const result = await store().unlockPassphrase(PASSPHRASE, 0);

    expect(result.status).toBe('ok');
    expect(store()).toMatchObject({ unlocked: true, mode: 'both' });
    await vi.waitFor(() => expect(store().vaultStatus?.unlocked).toBe(true));
  });

  it('gives the passphrase to the core and keeps nothing of it', async () => {
    answer({ unlock_passphrase: () => UNLOCKED });
    await store().unlockPassphrase(PASSPHRASE, 2);
    // With it goes which lock the user means to end.
    expect(callsOf('unlock_passphrase')).toEqual([{ passphrase: PASSPHRASE, locks: 2 }]);
    expect(JSON.stringify(store())).not.toContain(PASSPHRASE);
  });

  it('gives a refusal back and stays locked', async () => {
    answer({
      unlock_passphrase: refuse('wrong-passphrase'),
      unlock_keychain: refuse('device-key-missing'),
      create_vault: refuse('vault-exists'),
    });
    expect(await store().unlockPassphrase('no', 0)).toMatchObject({
      error: { code: 'wrong-passphrase' },
    });
    expect(await store().unlockKeychain(0)).toMatchObject({
      error: { code: 'device-key-missing' },
    });
    expect(await store().createVault('keychain', null, 0)).toMatchObject({
      error: { code: 'vault-exists' },
    });
    expect(store().unlocked).toBe(false);
  });

  it('ends also when the call itself breaks', async () => {
    answer({
      unlock_keychain: () => {
        throw new Error('the bridge is gone');
      },
    });
    expect(await store().unlockKeychain(0)).toMatchObject({ error: { code: 'internal' } });
  });
});

describe('changing the protection', () => {
  it('shows the new way and passes both passphrases on', async () => {
    useLockStore.setState({ unlocked: true, mode: 'passphrase' });
    answer({ change_vault_protection: () => UNLOCKED });

    await store().changeProtection('both', PASSPHRASE, null);

    expect(callsOf('change_vault_protection')).toEqual([
      { mode: 'both', currentPassphrase: PASSPHRASE, newPassphrase: null },
    ]);
    expect(store().mode).toBe('both');
  });
});

it('tells whether the disk has the last change, and can have it confirmed', async () => {
  store().applyStatus({ ...UNLOCKED, is_lasting: false });
  expect(store()).toMatchObject({ unlocked: true, isLasting: false });
  answer({ settle_vault: () => ({ ...UNLOCKED, changes: 2 }) });
  await store().settle();
  expect(store().isLasting).toBe(true);
});

describe('looking at the vault', () => {
  it('keeps the later of two looks, whichever ends first', async () => {
    const early = deferred<VaultStatusDto_Serialize>();
    answer({ vault_status: () => early.promise });
    const first = store().refreshVaultStatus();
    answer({ vault_status: () => VAULT });
    await store().refreshVaultStatus();

    early.resolve({ ...VAULT, exists: false });
    await first;

    expect(store().vaultStatus).toEqual(VAULT);
  });

  it('has no use for a look from before the last change', async () => {
    const early = deferred<VaultStatusDto_Serialize>();
    answer({
      vault_status: () => early.promise,
      set_vault_aside: () => ({ ...NO_VAULT, changes: 1 }),
    });
    const look = store().refreshVaultStatus();
    await store().putAside();
    expect(store().vaultStatus?.exists).toBe(false);
    early.resolve(VAULT);
    await look;
    expect(store().vaultStatus?.exists).toBe(false);
  });

  it('knows as much as before when a look fails', async () => {
    useLockStore.setState({ vaultStatus: VAULT });
    answer({ vault_status: refuse('internal') });
    await store().refreshVaultStatus();
    expect(store().vaultStatus).toEqual(VAULT);
  });
});

describe('opening the vault at startup', () => {
  it.each(['keychain', 'both'] as const)('opens one protected by %s by itself', async (mode) => {
    const opening = deferred<LockStatus_Serialize>();
    answer({ vault_status: () => ({ ...VAULT, mode }), auto_unlock: () => opening.promise });
    const starting = followed();
    await vi.waitFor(() => expect(store().autoUnlocking).toBe(true));

    opening.resolve(UNLOCKED);
    await starting;

    expect(store()).toMatchObject({ unlocked: true, autoUnlocking: false });
  });

  it('leaves it to the user when the keychain does not open it', async () => {
    answer({ vault_status: () => VAULT, auto_unlock: () => LOCKED });
    await followed();
    expect(store()).toMatchObject({ unlocked: false, autoUnlocking: false });
  });

  it.each([
    ['only a passphrase opens it', { ...VAULT, mode: 'passphrase' }],
    ['there is no vault', { ...VAULT, exists: false, mode: null }],
    ['the vault is damaged', { ...VAULT, mode: null, problem: 'damaged' }],
  ])('does not try when %s', async (_, vault) => {
    answer({ vault_status: () => vault });
    await followed();
    expect(callsOf('auto_unlock')).toHaveLength(0);
  });

  it('does not try when it is open already', async () => {
    answer({ lock_status: () => UNLOCKED, vault_status: () => VAULT });
    await followed();
    expect(callsOf('auto_unlock')).toHaveLength(0);
  });
});

it('locks', async () => {
  useLockStore.setState({ unlocked: true, identityCount: 3, mode: 'both' });
  answer({ lock: () => lockedAfter(store()) });
  await store().lock();
  expect(store()).toMatchObject({ unlocked: false, identityCount: 0, mode: null });
});
