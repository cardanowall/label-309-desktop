// @vitest-environment jsdom

// The window that opens the vault, or creates one, against a core that the test plays:
// which ways it offers, what it does with a refusal, and how it gets out of a vault that
// cannot be opened.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import '../test-support/jsdom-polyfills';
import type { VaultStatusDto_Serialize } from '../bindings';
import { useLockStore } from '../stores/lock-store';
import { askToUnlock, useUnlockStore } from '../stores/unlock-store';
import { answer, callsOf, deferred, playCore } from '../test-support/core';
import { renderWithIntl as render } from '../test-support/intl';
import { lockedAfter, lockedVault, NO_VAULT, openStatus } from '../test-support/lock-status';
import { UnlockDialog } from './unlock-dialog';

const PASSPHRASE = 'correct horse battery staple';
const refuse = (code: string) => () => {
  throw { code, message: 'x' };
};

// Opens the window on this vault; the core answers with `table`.
async function show(vault: VaultStatusDto_Serialize, table: Parameters<typeof answer>[0] = {}) {
  playCore({ vault_status: () => vault, ...table });
  useLockStore.setState({ ...useLockStore.getInitialState(), vaultStatus: vault }, true);
  useUnlockStore.setState({ isOpen: false });
  render(<UnlockDialog />);
  act(askToUnlock);
  await screen.findByTestId('unlock-dialog');
}

const field = (id: string) => screen.getByTestId(id) as HTMLInputElement;
const type = (id: string, value: string) => fireEvent.change(field(id), { target: { value } });
const click = (id: string) => fireEvent.click(screen.getByTestId(id));
const send = (id: string) => fireEvent.submit(field(id).closest('form') as HTMLFormElement);
const closed = () => waitFor(() => expect(screen.queryByTestId('unlock-dialog')).toBeNull());

beforeEach(() => playCore());
afterEach(cleanup);

describe('opening a vault', () => {
  it.each([
    ['passphrase', true, false],
    ['keychain', false, true],
    ['both', true, true],
  ] as const)('offers what opens one protected by %s', async (mode, passphrase, keychain) => {
    await show(lockedVault(mode));
    expect(screen.queryByTestId('unlock-passphrase-input') !== null).toBe(passphrase);
    expect(screen.queryByTestId('unlock-keychain') !== null).toBe(keychain);
  });

  it('sends the passphrase, and closes when the vault is open', async () => {
    await show(lockedVault('passphrase'), { unlock_passphrase: () => openStatus('passphrase') });
    expect(field('unlock-passphrase-input').type).toBe('password');
    type('unlock-passphrase-input', PASSPHRASE);
    send('unlock-passphrase-input');
    await closed();
    expect(callsOf('unlock_passphrase')).toEqual([{ passphrase: PASSPHRASE, locks: 0 }]);
  });

  it('opens it with the keychain', async () => {
    await show(lockedVault('keychain'), { unlock_keychain: () => openStatus('keychain') });
    click('unlock-keychain');
    await closed();
  });

  it('keeps no passphrase while the core works on it, and takes none', async () => {
    const opening = deferred();
    await show(lockedVault('passphrase'), { unlock_passphrase: () => opening.promise });
    type('unlock-passphrase-input', PASSPHRASE);
    send('unlock-passphrase-input');
    expect(field('unlock-passphrase-input').value).toBe('');
    expect(field('unlock-passphrase-input').readOnly).toBe(true);
    opening.resolve(openStatus('passphrase'));
    await closed();
  });

  it('forgets a typed passphrase when the app is told to lock', async () => {
    await show(lockedVault('passphrase'));
    type('unlock-passphrase-input', PASSPHRASE);
    act(() => useLockStore.getState().applyStatus(lockedAfter(useLockStore.getState())));
    expect(field('unlock-passphrase-input').value).toBe('');
  });

  it('closes when the vault was opened elsewhere', async () => {
    await show(lockedVault('both'));
    useLockStore.getState().applyStatus(openStatus('both'));
    await closed();
  });

  it('tells of a wrong passphrase, forgets it, and lets the user try again', async () => {
    await show(lockedVault('passphrase'), { unlock_passphrase: refuse('wrong-passphrase') });
    type('unlock-passphrase-input', 'something else');
    send('unlock-passphrase-input');

    const alert = await screen.findByRole('alert');
    expect(field('unlock-passphrase-input').value).toBe('');
    expect(field('unlock-passphrase-input').getAttribute('aria-describedby')).toBe(alert.id);

    answer({ unlock_passphrase: () => openStatus('passphrase') });
    type('unlock-passphrase-input', PASSPHRASE);
    send('unlock-passphrase-input');
    await closed();
  });

  it('still takes the passphrase when the keychain does not have the key', async () => {
    await show(lockedVault('both'), {
      unlock_keychain: refuse('device-key-missing'),
      unlock_passphrase: () => openStatus('both'),
    });
    click('unlock-keychain');
    await screen.findByRole('alert');
    type('unlock-passphrase-input', PASSPHRASE);
    send('unlock-passphrase-input');
    await closed();
  });
});

describe.each(['rollback-detected', 'revision-unknown'])('a vault refused with %s', (code) => {
  const refused = { unlock_passphrase: refuse(code), unlock_keychain: refuse(code) };
  const accepted = (table: Parameters<typeof answer>[0]) => ({
    ...refused,
    accept_refused_vault: () => answer(table),
  });

  const sendPassphrase = (): void => {
    type('unlock-passphrase-input', PASSPHRASE);
    send('unlock-passphrase-input');
  };

  it.each(['passphrase', 'both'] as const)(
    'protected by %s asks for the passphrase again where the keychain does not open it',
    async (mode) => {
      await show(
        lockedVault(mode),
        accepted({
          unlock_keychain: refuse('keychain-unavailable'),
          unlock_passphrase: () => openStatus(mode),
        }),
      );
      sendPassphrase();
      fireEvent.click(await screen.findByTestId('unlock-accept'));
      await screen.findByRole('status');
      expect(screen.queryByRole('alert')).toBeNull();
      expect(document.activeElement).toBe(field('unlock-passphrase-input'));
      expect(field('unlock-passphrase-input').value).toBe('');
      sendPassphrase();
      await closed();
    },
  );

  it('does not open it when the user has locked it again meanwhile', async () => {
    const asked = deferred<unknown>();
    await show(lockedVault('keychain'), { ...refused, accept_refused_vault: () => asked.promise });
    click('unlock-keychain');
    fireEvent.click(await screen.findByTestId('unlock-accept'));
    await waitFor(() => expect(callsOf('accept_refused_vault')).toHaveLength(1));
    act(() => useLockStore.getState().applyStatus(lockedAfter(useLockStore.getState())));
    asked.resolve(NO_VAULT);
    await waitFor(() => expect(callsOf('unlock_keychain')).toHaveLength(2));
    // It goes with the lock the user knew of, and the core leaves the vault as it is.
    expect(callsOf('unlock_keychain')[1]).toEqual({ locks: 0 });
  });

  it('stays closed when the user does not, and can be asked for again', async () => {
    await show(lockedVault('keychain'), {
      ...refused,
      accept_refused_vault: refuse('confirmation-denied'),
    });
    click('unlock-keychain');
    fireEvent.click(await screen.findByTestId('unlock-accept'));
    await screen.findByRole('status');
    expect(field('unlock-accept').disabled).toBe(false);
    expect(callsOf('unlock_keychain')).toHaveLength(1);
  });
});

// The keychain that knows it for an older one can be read. One that does not know has kept the
// app out, and the user who said no to it is not asked again.
it.each([
  ['rollback-detected', 1],
  ['revision-unknown', 0],
])('the keychain may open a vault refused with %s: %i', async (code, times) => {
  await show(lockedVault('both'), {
    unlock_passphrase: refuse(code),
    accept_refused_vault: () => null,
    unlock_keychain: () => openStatus('both'),
  });
  type('unlock-passphrase-input', PASSPHRASE);
  send('unlock-passphrase-input');
  fireEvent.click(await screen.findByTestId('unlock-accept'));
  if (times > 0) await closed();
  else await screen.findByRole('status');
  expect(callsOf('unlock_keychain')).toHaveLength(times);
});

describe('a vault that cannot be opened', () => {
  // The core has moved the file: from now on there is no vault.
  const setAside = { set_vault_aside: () => ({ ...NO_VAULT, changes: 1 }) };

  it('is put aside when its passphrase is forgotten, and a new one is created', async () => {
    await show(lockedVault('passphrase'), {
      ...setAside,
      create_vault: () => openStatus('keychain'),
    });
    click('unlock-give-up');
    click('vault-put-aside-submit');

    await screen.findByTestId('create-vault-form');
    click('vault-mode-keychain');
    click('create-vault-submit');
    await closed();
    expect(callsOf('create_vault')).toEqual([{ mode: 'keychain', passphrase: null, locks: 0 }]);
  });

  it('makes room for a new one also when the core cannot be asked again', async () => {
    await show(lockedVault('passphrase'), { ...setAside, vault_status: refuse('internal') });
    click('unlock-give-up');
    click('vault-put-aside-submit');
    await screen.findByTestId('create-vault-form');
  });

  it('is left alone when the user goes back', async () => {
    await show(lockedVault('passphrase'));
    click('unlock-give-up');
    click('vault-back');
    expect(screen.queryByTestId('unlock-form')).not.toBeNull();
    expect(callsOf('set_vault_aside')).toHaveLength(0);
  });

  it('stays where it is when the user does not confirm', async () => {
    await show(lockedVault('passphrase'), { set_vault_aside: refuse('confirmation-denied') });
    click('unlock-give-up');
    click('vault-put-aside-submit');
    await screen.findByRole('status');
    expect(screen.queryByTestId('vault-put-aside')).not.toBeNull();
  });

  it.each([
    ['keychain', 'unlock_keychain', 'device-key-missing'],
    ['keychain', 'unlock_keychain', 'vault-corrupt'],
  ] as const)('can be put aside once %s was refused with %s: %s', async (mode, command, code) => {
    await show(lockedVault(mode), { [command]: refuse(code), ...setAside });
    click('unlock-keychain');
    fireEvent.click(await screen.findByTestId('vault-put-aside-submit'));
    await screen.findByTestId('create-vault-form');
  });

  it('is not even tried when it is damaged', async () => {
    await show({ ...lockedVault('both'), mode: null, problem: 'damaged' }, setAside);
    expect(screen.queryByTestId('unlock-form')).toBeNull();
    expect(screen.queryByTestId('vault-back')).toBeNull();
    click('vault-put-aside-submit');
    await screen.findByTestId('create-vault-form');
  });

  it.each(['newer-format', 'unreadable'] as const)(
    'is not to be put aside when it is %s, but looked at again',
    async (problem) => {
      await show({ ...lockedVault('both'), mode: null, problem });
      expect(screen.queryByTestId('vault-put-aside-submit')).toBeNull();
      answer({ vault_status: () => lockedVault('both') });
      click('vault-look-again');
      await screen.findByTestId('unlock-form');
    },
  );
});

describe('creating a vault', () => {
  it('sends the passphrase that was typed twice', async () => {
    await show(NO_VAULT, { create_vault: () => openStatus('both') });
    click('vault-mode-both');
    type('vault-new-passphrase', PASSPHRASE);
    type('vault-new-passphrase-again', PASSPHRASE);
    click('create-vault-submit');
    await closed();
    expect(callsOf('create_vault')).toEqual([{ mode: 'both', passphrase: PASSPHRASE, locks: 0 }]);
  });

  it.each([
    ['too short', '1234567', '1234567'],
    // Seven characters, although twice as many units.
    ['too short in characters', '😀😀😀😀😀😀😀', '😀😀😀😀😀😀😀'],
    ['not the same twice', PASSPHRASE, 'correct horse battery stable'],
  ])('asks the core for nothing with a passphrase %s', async (_, first, again) => {
    await show(NO_VAULT);
    type('vault-new-passphrase', first);
    type('vault-new-passphrase-again', again);
    click('create-vault-submit');
    await screen.findByRole('alert');
    expect(callsOf('create_vault')).toHaveLength(0);
  });

  it('can be tried another way when the keychain is not available', async () => {
    await show(NO_VAULT, { create_vault: refuse('keychain-unavailable') });
    click('vault-mode-keychain');
    click('create-vault-submit');
    await screen.findByRole('alert');
    click('vault-mode-passphrase');
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByTestId('vault-new-passphrase')).not.toBeNull();

    // What was typed for a way that is not taken is not kept for it.
    type('vault-new-passphrase', PASSPHRASE);
    click('vault-mode-keychain');
    click('vault-mode-passphrase');
    expect(field('vault-new-passphrase').value).toBe('');
  });
});
