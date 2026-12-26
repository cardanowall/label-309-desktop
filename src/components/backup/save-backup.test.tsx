// @vitest-environment jsdom

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import type { IpcErrorCode, UnlockMode } from '../../bindings';
import { useLockStore } from '../../stores/lock-store';
import { useProviderStore } from '../../stores/provider';
import { useToastStore } from '../../stores/toast-store';
import { answer, callsOf, deferred, playCore } from '../../test-support/core';
import { gatewayWith } from '../../test-support/gateway';
import { lockedAfter, lockedVault, openStatus } from '../../test-support/lock-status';
import { openScreen, typeInto } from '../../test-support/screen';
import { SaveBackup } from './save-backup';

const PASSPHRASE = 'correct horse battery';
const SAVED = { file_name: 'mine.cwbackup', without_key: [] };

function show(vault: UnlockMode | 'closed'): void {
  playCore({
    save_archive: () => SAVED,
    vault_status: () => lockedVault('passphrase'),
  });
  useLockStore.setState(
    { ...useLockStore.getInitialState(), vaultStatus: lockedVault('passphrase') },
    true,
  );
  if (vault !== 'closed') useLockStore.getState().applyStatus(openStatus(vault));
  useProviderStore.setState(
    { ...useProviderStore.getInitialState(), providers: [gatewayWith()], hydrated: true },
    true,
  );
  openScreen(<SaveBackup />);
  fireEvent.click(screen.getByTestId('backup-save-open'));
}

function choosePassphrase(value = PASSPHRASE, again = value): void {
  typeInto('vault-new-passphrase', value);
  typeInto('vault-new-passphrase-again', again);
}

const submit = () => fireEvent.submit(screen.getByTestId('backup-save-form'));
const calls = () => callsOf('save_archive');
const refuse = (code: IpcErrorCode) => () => {
  throw { code, message: 'x' };
};

afterEach(cleanup);

it('puts nothing secret in unless the user says so, and then asks for no other passphrase', async () => {
  show('passphrase');
  choosePassphrase();
  expect(screen.queryByTestId('backup-vault-passphrase')).toBeNull();
  submit();
  expect(calls()).toEqual([
    { withIdentities: false, withKeys: false, passphrase: PASSPHRASE, vaultPassphrase: null },
  ]);
  const toast = await screen.findByTestId('toast');
  expect(toast.dataset['tone']).toBe('done');
  expect(toast.textContent).toContain('mine.cwbackup');
  expect(screen.queryByTestId('backup-save-form')).toBeNull();
});

describe('with identities or API keys in it', () => {
  it('the passphrase of the vault is proved', () => {
    show('both');
    fireEvent.click(screen.getByTestId('backup-with-keys'));
    choosePassphrase();
    submit();
    expect(calls()).toEqual([]);
    typeInto('backup-vault-passphrase', 'the one of the vault');
    submit();
    expect(calls()).toEqual([
      {
        withIdentities: false,
        withKeys: true,
        passphrase: PASSPHRASE,
        vaultPassphrase: 'the one of the vault',
      },
    ]);
  });

  it('a vault without one has nothing to prove', () => {
    show('keychain');
    fireEvent.click(screen.getByTestId('backup-with-identities'));
    expect(screen.queryByTestId('backup-vault-passphrase')).toBeNull();
    choosePassphrase();
    submit();
    expect(calls()).toEqual([
      { withIdentities: true, withKeys: false, passphrase: PASSPHRASE, vaultPassphrase: null },
    ]);
  });

  it('they wait for the vault to be open, and the rest does not', async () => {
    show('closed');
    expect(screen.queryByTestId('backup-with-identities')).toBeNull();
    fireEvent.click(screen.getByTestId('backup-save-unlock'));
    expect(await screen.findByTestId('unlock-form')).toBeTruthy();
    act(() => useLockStore.getState().applyStatus(openStatus('passphrase')));
    expect(await screen.findByTestId('backup-with-identities')).toBeTruthy();
    // Opening the vault has not sent this form.
    expect(calls()).toEqual([]);
  });

  it('what was typed to prove the vault is gone when nothing secret is wanted any more', () => {
    show('passphrase');
    fireEvent.click(screen.getByTestId('backup-with-identities'));
    typeInto('backup-vault-passphrase', 'the one of the vault');
    fireEvent.click(screen.getByTestId('backup-with-identities'));
    fireEvent.click(screen.getByTestId('backup-with-identities'));
    const field = screen.getByTestId('backup-vault-passphrase') as HTMLInputElement;
    expect(field.value).toBe('');
  });

  it('a key that is gone from the keychain is named, and the backup is not called whole', async () => {
    show('keychain');
    const gateway = { label: 'Work', base_url: 'https://gateway.example' };
    answer({ save_archive: () => ({ ...SAVED, without_key: [gateway] }) });
    fireEvent.click(screen.getByTestId('backup-with-keys'));
    choosePassphrase();
    submit();
    const said = (await screen.findByTestId('backup-saved-without')).textContent;
    expect(said).toContain(gateway.base_url);
    expect(screen.queryByTestId('toast')).toBeNull();
    fireEvent.click(screen.getByTestId('backup-saved-done'));
    expect(screen.queryByTestId('backup-save-dialog')).toBeNull();
    // And the next one begins anew.
    fireEvent.click(screen.getByTestId('backup-save-open'));
    expect(screen.getByTestId('backup-save-form')).toBeTruthy();
  });

  it('nothing is saved before it is known whether there are any', () => {
    show('passphrase');
    choosePassphrase();
    const button = screen.getByTestId('backup-save-submit') as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    act(() => useProviderStore.setState({ providers: [], hydrated: false }));
    expect(button.disabled).toBe(true);
    submit();
    expect(calls()).toEqual([]);
  });
});

it('a passphrase that will not do is said before anything is asked', () => {
  show('passphrase');
  choosePassphrase('short');
  submit();
  const tooShort = screen.getByRole('alert').textContent;
  choosePassphrase(PASSPHRASE, 'something else');
  submit();
  expect(screen.getByRole('alert').textContent).not.toBe(tooShort);
  choosePassphrase('a'.repeat(4097));
  submit();
  expect(screen.getByRole('alert').textContent).not.toBe(tooShort);
  expect(calls()).toEqual([]);
  // One sign is two letters in the form in which the passphrase is used.
  choosePassphrase('oﬃce12');
  submit();
  expect(calls()).toHaveLength(1);
});

it('goes on where the user was when they close the choice of a place', async () => {
  show('passphrase');
  answer({ save_archive: () => ({ ...SAVED, file_name: null }) });
  choosePassphrase();
  submit();
  const button = screen.getByTestId('backup-save-submit') as HTMLButtonElement;
  await waitFor(() => expect(button.disabled).toBe(false));
  expect(screen.queryByTestId('toast')).toBeNull();
  submit();
  expect(calls()).toHaveLength(2);
});

it('a form that was left says what came of it, and leaves the next one alone', async () => {
  show('passphrase');
  const [first, second] = [deferred<unknown>(), deferred<unknown>()];
  const leaveWith = (saving: Promise<unknown>) => {
    answer({ save_archive: () => saving });
    choosePassphrase();
    submit();
    fireEvent.keyDown(screen.getByTestId('backup-save-form'), { key: 'Escape' });
    fireEvent.click(screen.getByTestId('backup-save-open'));
  };
  leaveWith(first.promise);
  typeInto('vault-new-passphrase', 'of the second');
  await act(async () => first.resolve(SAVED));
  expect(screen.getByTestId('toast').dataset['tone']).toBe('done');
  const field = screen.getByTestId('vault-new-passphrase') as HTMLInputElement;
  expect(field.value).toBe('of the second');

  // Escape puts away a message before the window under it.
  act(() => useToastStore.setState({ toasts: [] }));
  leaveWith(second.promise);
  await act(async () => second.reject({ code: 'save-failed', message: 'x' }));
  expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
  expect(screen.queryByRole('alert')).toBeNull();
});

it('says why it was not saved, and that the user declined is no error', async () => {
  show('passphrase');
  fireEvent.click(screen.getByTestId('backup-with-identities'));
  choosePassphrase();
  const attempt = async (code: IpcErrorCode, role: 'alert' | 'status') => {
    answer({ save_archive: refuse(code) });
    typeInto('backup-vault-passphrase', 'typed');
    submit();
    return (await screen.findByRole(role)).textContent;
  };
  await attempt('confirmation-denied', 'status');
  expect(screen.queryByRole('alert')).toBeNull();
  const wrong = await attempt('wrong-passphrase', 'alert');
  // It is about the vault, whose passphrase has to be typed again.
  const field = screen.getByTestId('backup-vault-passphrase') as HTMLInputElement;
  expect(field.getAttribute('aria-invalid')).toBe('true');
  expect(field.value).toBe('');
  expect(await attempt('save-failed', 'alert')).not.toBe(wrong);
});

it('a lock takes away what was typed', async () => {
  show('passphrase');
  choosePassphrase();
  act(() => useLockStore.getState().applyStatus(lockedAfter(useLockStore.getState())));
  const field = (await screen.findByTestId('vault-new-passphrase')) as HTMLInputElement;
  expect(field.value).toBe('');
});
