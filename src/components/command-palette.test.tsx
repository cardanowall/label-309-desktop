// @vitest-environment jsdom

// The palette finds what the app can do by a part of its name and does it from the
// keyboard, and afterwards the focus is where the user goes on.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type { ContactDto_Serialize } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { CommandPalette } from './command-palette';
import { ScreenTitle } from './screen-title';
import { useActiveIdentityStore } from '../stores/active-identity-store';
import { useComposeStore } from '../stores/compose-store';
import { useLockStore } from '../stores/lock-store';
import { usePaletteStore } from '../stores/palette-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { callsOf, playCore } from '../test-support/core';
import { lockedAfter, lockedVault, NO_VAULT } from '../test-support/lock-status';
import { openScreen, rowIds, typeInto } from '../test-support/screen';

const identity = (id: string) => ({
  identity_id: id,
  ed25519_pub: 'aa'.repeat(32),
  x25519_pub: 'bb'.repeat(32),
  xwing_pub: 'cc'.repeat(1216),
  fingerprint: 'aa'.repeat(32),
  age_recipient: 'age1classical',
  age1pqc_recipient: 'age1pqc1hybrid',
  archived: false,
  created_at: '2026-01-01T00:00:00Z',
});

const contact = (label: string, key: string, address: string | null): ContactDto_Serialize => ({
  ed25519_pub: key.repeat(32),
  label,
  x25519_recipient: address,
  xwing_recipient: null,
  verified_via: null,
  verified_at: null,
  notes: null,
  added_at: '1760000000',
  fingerprint: key.repeat(32),
});

const field = (): HTMLElement => screen.getByRole('combobox');
const press = (key: string, more: object = {}): void =>
  void fireEvent.keyDown(field(), { key, ...more });
const active = (): string | undefined =>
  document.getElementById(field().getAttribute('aria-activedescendant') ?? '')?.dataset['testid'];
const isOpen = (): boolean => screen.queryByRole('combobox') !== null;

const toggle = (): void => act(() => usePaletteStore.getState().toggle());

function open(): void {
  openScreen(
    <>
      <main id="main-content" tabIndex={-1}>
        <ScreenTitle />
        <button>before</button>
      </main>
      <CommandPalette />
    </>,
  );
  screen.getByRole('button', { name: 'before' }).focus();
  toggle();
}

beforeEach(() => {
  playCore({
    list_identities: () => [identity('work'), identity('home')],
    list_identities_labeled: () => [
      { identity_id: 'work', label: 'Работа' },
      { identity_id: 'home', label: 'Émile' },
    ],
    list_contacts: () => [
      contact('Emilia', '01', 'age1emilia'),
      contact('Emil without an address', '02', null),
    ],
    lock: () => lockedAfter({ changes: 1, locks: 0 }),
  });
  usePaletteStore.setState(usePaletteStore.getInitialState());
  useRouteStore.setState(useRouteStore.getInitialState());
  useComposeStore.setState(useComposeStore.getInitialState());
  useActiveIdentityStore.setState(useActiveIdentityStore.getInitialState());
  useProviderStore.setState(useProviderStore.getInitialState());
  useLockStore.setState({
    ...useLockStore.getInitialState(),
    unlocked: true,
    changes: 1,
    vaultStatus: lockedVault('passphrase', { unlocked: true }),
  });
});
afterEach(cleanup);

it('goes to the screen that was found', async () => {
  open();
  await waitFor(() => expect(document.activeElement).toBe(field()));
  typeInto('palette-field', 'cont');
  expect(rowIds()).toContain('palette-contacts');
  expect(active()).toBe(rowIds()[0]);
  fireEvent.click(screen.getByTestId('palette-contacts'));
  expect(isOpen()).toBe(false);
  expect(useRouteStore.getState().route).toBe('contacts');
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('heading')));
});

it('goes through what is found with the arrows, and round at its ends', async () => {
  open();
  const all = rowIds();
  expect(active()).toBe(all[0]);
  press('ArrowUp');
  expect(active()).toBe(all.at(-1));
  press('ArrowDown');
  press('ArrowDown');
  expect(active()).toBe(all[1]);
  // While a word is being put together, Enter ends the word.
  press('Enter', { isComposing: true });
  press('Enter', { keyCode: 229 });
  expect(isOpen()).toBe(true);
  press('Enter');
  expect(isOpen()).toBe(false);
  expect(useRouteStore.getState().route).toBe(all[1]!.replace('palette-', ''));
});

it('finds people by a part of the name, whatever the case and the accents', async () => {
  open();
  await waitFor(() => expect(callsOf('list_contacts')).toHaveLength(1));
  // They are not listed before something is typed.
  expect(rowIds().filter((id) => /identity|contact-/.test(id ?? ''))).toEqual([]);
  typeInto('palette-field', 'EMIL');
  await waitFor(() =>
    expect(rowIds()).toEqual(['palette-identity-home', `palette-contact-${'01'.repeat(32)}`]),
  );
  typeInto('palette-field', 'рабо');
  await waitFor(() => expect(rowIds()).toEqual(['palette-identity-work']));
  typeInto('palette-field', 'nothing has this name');
  expect(screen.getByTestId('palette-nothing')).toBeDefined();
  press('Enter');
  expect(isOpen()).toBe(true);
});

it('publishes as the identity, and gives the focus back', async () => {
  open();
  typeInto('palette-field', 'emile');
  await waitFor(() => expect(active()).toBe('palette-identity-home'));
  press('Enter');
  expect(useActiveIdentityStore.getState().activeIdentityId).toBe('home');
  await waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'before' })),
  );
});

it('writes to the contact', async () => {
  open();
  typeInto('palette-field', 'emilia');
  await waitFor(() => expect(rowIds()).toHaveLength(1));
  press('Enter');
  expect(useRouteStore.getState().route).toBe('compose');
  await waitFor(() =>
    expect(useComposeStore.getState().recipients.map((one) => one.classical)).toEqual([
      'age1emilia',
    ]),
  );
});

it('closes the vault, and opens it with the dialog for that', async () => {
  open();
  fireEvent.click(screen.getByTestId('palette-lock'));
  await waitFor(() => expect(useLockStore.getState().unlocked).toBe(false));
  toggle();
  fireEvent.click(await screen.findByTestId('palette-unlock'));
  const passphrase = await screen.findByTestId('unlock-form');
  await waitFor(() => expect(passphrase.contains(document.activeElement)).toBe(true));
  expect(isOpen()).toBe(false);
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'before' })),
  );
});

it('offers only what can be done now', () => {
  useLockStore.setState({ unlocked: false, vaultStatus: NO_VAULT });
  open();
  const offered = rowIds();
  expect(offered).toContain('palette-gateway');
  for (const id of ['palette-lock', 'palette-unlock', 'palette-sync']) {
    expect(offered).not.toContain(id);
  }
});
