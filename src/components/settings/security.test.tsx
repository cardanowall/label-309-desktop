// @vitest-environment jsdom

// The security part of the settings, against a core that the test plays: whether the vault
// is open, what is asked for before its protection is changed, and what goes to the core.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import type { LockStatus_Serialize, UnlockMode } from '../../bindings';
import { useLockStore } from '../../stores/lock-store';
import { answer, callsOf, deferred, playCore, say } from '../../test-support/core';
import { lockedAfter, lockedVault, NO_VAULT, openStatus } from '../../test-support/lock-status';
import { openScreen } from '../../test-support/screen';
import { SecuritySettings } from './security';

const CURRENT = 'correct horse battery staple';
const NEXT = 'a new passphrase';
const refuse = (code: string) => () => {
  throw { code, message: 'x' };
};

// Shows the section of an open vault. The core makes every change that is asked for.
function show(mode: UnlockMode): void {
  playCore({
    change_vault_protection: ({ mode: next }: { mode: UnlockMode }) =>
      openStatus(next, { changes: 2 }),
  });
  useLockStore.setState(
    { ...useLockStore.getInitialState(), vaultStatus: lockedVault(mode) },
    true,
  );
  useLockStore.getState().applyStatus(openStatus(mode));
  openScreen(<SecuritySettings />);
}

const field = (id: string) => screen.getByTestId(id) as HTMLInputElement;
const type = (id: string, value: string) => fireEvent.change(field(id), { target: { value } });
const click = (id: string) => fireEvent.click(screen.getByTestId(id));
const closed = () => waitFor(() => expect(screen.queryByTestId('protection-dialog')).toBeNull());

const vaultState = () => screen.getByTestId('settings-vault').dataset['state'];

afterEach(cleanup);

describe('the vault', () => {
  it('is closed at once, and opened with what opens it', async () => {
    show('passphrase');
    const opened = useLockStore.getState();
    answer({ lock: () => lockedAfter(opened) });
    expect(vaultState()).toBe('open');
    click('settings-vault-action');
    await waitFor(() => expect(vaultState()).toBe('closed'));
    click('settings-vault-action');
    expect(await screen.findByTestId('unlock-form')).not.toBeNull();
  });

  it('is made here when there is none, and has nothing that protects it', async () => {
    playCore();
    useLockStore.setState({ ...useLockStore.getInitialState(), vaultStatus: NO_VAULT }, true);
    openScreen(<SecuritySettings />);
    expect(vaultState()).toBe('none');
    expect(screen.queryByTestId('settings-protection')).toBeNull();
    click('settings-vault-action');
    expect(await screen.findByTestId('create-vault-form')).not.toBeNull();
  });

  it('is not said to be missing before that is known', () => {
    playCore();
    useLockStore.setState(useLockStore.getInitialState(), true);
    openScreen(<SecuritySettings />);
    expect(screen.queryByTestId('settings-vault')).toBeNull();
  });
});

it('changes the passphrase and nothing else', async () => {
  show('both');
  click('settings-change-passphrase');
  type('vault-current-passphrase', CURRENT);
  type('vault-new-passphrase', NEXT);
  type('vault-new-passphrase-again', NEXT);
  click('protection-submit');
  await closed();
  expect(callsOf('change_vault_protection')).toEqual([
    { mode: 'both', currentPassphrase: CURRENT, newPassphrase: NEXT },
  ]);
  expect(screen.getByTestId('toast').dataset['tone']).toBe('done');
});

describe('changing the way', () => {
  it('keeps the passphrase that there is', async () => {
    show('passphrase');
    click('settings-change-mode');
    click('vault-mode-both');
    expect(screen.queryByTestId('vault-new-passphrase')).toBeNull();
    type('vault-current-passphrase', CURRENT);
    click('protection-submit');
    await closed();
    expect(callsOf('change_vault_protection')).toEqual([
      { mode: 'both', currentPassphrase: CURRENT, newPassphrase: null },
    ]);
    expect(useLockStore.getState().mode).toBe('both');
  });

  it('takes the first passphrase of a vault that had none', async () => {
    show('keychain');
    expect(screen.queryByTestId('settings-change-passphrase')).toBeNull();
    click('settings-change-mode');
    click('vault-mode-passphrase');
    expect(screen.queryByTestId('vault-current-passphrase')).toBeNull();
    type('vault-new-passphrase', NEXT);
    type('vault-new-passphrase-again', NEXT);
    click('protection-submit');
    await closed();
    expect(callsOf('change_vault_protection')).toEqual([
      { mode: 'passphrase', currentPassphrase: null, newPassphrase: NEXT },
    ]);
  });

  it('asks for the passphrase also when the vault is to have none', () => {
    show('both');
    click('settings-change-mode');
    click('vault-mode-keychain');
    expect(field('protection-submit').disabled).toBe(true);
    type('vault-current-passphrase', CURRENT);
    expect(field('protection-submit').disabled).toBe(false);
  });

  it('has nothing to do as long as the way is the same', () => {
    show('keychain');
    click('settings-change-mode');
    expect(field('protection-submit').disabled).toBe(true);
  });
});

it('keeps no passphrase while the core works on it, and takes none', async () => {
  show('passphrase');
  const changing = deferred<LockStatus_Serialize>();
  answer({ change_vault_protection: () => changing.promise });
  click('settings-change-passphrase');
  type('vault-current-passphrase', CURRENT);
  type('vault-new-passphrase', NEXT);
  type('vault-new-passphrase-again', NEXT);
  click('protection-submit');
  for (const id of ['vault-current-passphrase', 'vault-new-passphrase']) {
    expect(field(id).value).toBe('');
    expect(field(id).readOnly).toBe(true);
  }
  changing.resolve(openStatus('passphrase', { changes: 2 }));
  await closed();
});

describe('a change that is not made', () => {
  const tryToChange = (): void => {
    click('settings-change-passphrase');
    type('vault-current-passphrase', CURRENT);
    type('vault-new-passphrase', NEXT);
    type('vault-new-passphrase-again', NEXT);
    click('protection-submit');
  };

  it('is told of, at the field it is about, and nothing typed stays', async () => {
    show('passphrase');
    answer({ change_vault_protection: refuse('wrong-passphrase') });
    tryToChange();
    const alert = await screen.findByRole('alert');
    expect(field('vault-current-passphrase').getAttribute('aria-describedby')).toBe(alert.id);
    for (const id of [
      'vault-current-passphrase',
      'vault-new-passphrase',
      'vault-new-passphrase-again',
    ]) {
      expect(field(id).value).toBe('');
    }
  });

  it('is no error when the user did not confirm it', async () => {
    show('passphrase');
    answer({ change_vault_protection: refuse('confirmation-denied') });
    tryToChange();
    await waitFor(() => expect(field('protection-submit').disabled).toBe(true));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByTestId('protection-form')).not.toBeNull();
  });

  it('does not reach the core with a new passphrase that differs from its repetition', () => {
    show('passphrase');
    click('settings-change-passphrase');
    type('vault-current-passphrase', CURRENT);
    type('vault-new-passphrase', NEXT);
    type('vault-new-passphrase-again', CURRENT);
    click('protection-submit');
    expect(callsOf('change_vault_protection')).toHaveLength(0);
    expect(field('vault-new-passphrase').getAttribute('aria-invalid')).toBe('true');
    expect(field('vault-current-passphrase').getAttribute('aria-invalid')).toBe('false');
    expect(field('vault-current-passphrase').value).toBe(CURRENT);
  });
});

it('is put away by a lock, and does not come back with the next unlock', async () => {
  show('passphrase');
  answer({ lock_status: () => openStatus('passphrase') });
  await act(async () => void useLockStore.getState().follow());
  click('settings-change-passphrase');
  type('vault-current-passphrase', CURRENT);

  // The two may be seen as one change.
  act(() => {
    const locked = lockedAfter(useLockStore.getState());
    say('lock-state-changed', locked);
    say('lock-state-changed', openStatus('passphrase', { changes: 3, locks: locked.locks }));
  });
  await closed();
  click('settings-change-passphrase');
  expect(field('vault-current-passphrase').value).toBe('');
});

it('shows what protects a locked vault, and lets nothing be changed', () => {
  playCore();
  useLockStore.setState(
    { ...useLockStore.getInitialState(), vaultStatus: lockedVault('both') },
    true,
  );
  openScreen(<SecuritySettings />);
  expect(field('settings-change-passphrase').disabled).toBe(true);
  expect(field('settings-change-mode').disabled).toBe(true);
});
