// @vitest-environment jsdom

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type { IdentityProjection } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { IdentityMenu } from './identity-menu';
import { useActiveIdentityStore } from '../stores/active-identity-store';
import { useLockStore } from '../stores/lock-store';
import { callsOf, playCore } from '../test-support/core';
import { lockedAfter, lockedVault, NO_VAULT } from '../test-support/lock-status';
import { openScreen } from '../test-support/screen';

function identityFor(id: string, archived = false): IdentityProjection {
  return {
    identity_id: id,
    ed25519_pub: 'aa'.repeat(32),
    x25519_pub: 'bb'.repeat(32),
    xwing_pub: 'cc'.repeat(1216),
    fingerprint: 'aa'.repeat(32),
    age_recipient: 'age1classical',
    age1pqc_recipient: 'age1pqc1hybrid',
    archived,
    created_at: '2026-01-01T00:00:00Z',
  };
}

beforeEach(() => {
  playCore({
    list_identities: () => [identityFor('work'), identityFor('home')],
    list_identities_labeled: () => [
      { identity_id: 'work', label: 'Work' },
      { identity_id: 'home', label: 'Home' },
    ],
    lock: () => lockedAfter({ changes: 1, locks: 0 }),
  });
  useActiveIdentityStore.setState(useActiveIdentityStore.getInitialState());
  useLockStore.setState({
    ...useLockStore.getInitialState(),
    unlocked: true,
    changes: 1,
    vaultStatus: lockedVault('passphrase', { unlocked: true }),
  });
});
afterEach(cleanup);

const menu = (): HTMLElement => screen.getByTestId('identity-menu');
const openMenu = (): void => void fireEvent.keyDown(menu(), { key: 'Enter' });
const active = (): string | null => screen.getByTestId('active-identity-name').textContent;

it('changes the identity that new records are published as', async () => {
  openScreen(<IdentityMenu />);
  await waitFor(() => expect(active()).toBe('Work'));
  openMenu();
  expect(screen.getByTestId('identity-choice-work').getAttribute('aria-checked')).toBe('true');
  fireEvent.click(screen.getByTestId('identity-choice-home'));
  expect(active()).toBe('Home');
  expect(useActiveIdentityStore.getState().activeIdentityId).toBe('home');
});

it('locks the vault, after which it knows no names and offers to open it', async () => {
  openScreen(<IdentityMenu />);
  await waitFor(() => expect(active()).toBe('Work'));
  expect(screen.queryByTestId('locked-callout')).toBeNull();
  openMenu();
  fireEvent.click(screen.getByTestId('lock-vault'));
  await waitFor(() => expect(callsOf('lock')).toHaveLength(1));
  await screen.findByTestId('locked-callout');
  expect(menu().dataset['lockState']).toBe('locked');
  await waitFor(() => expect(active()).not.toBe('Work'));
  fireEvent.click(screen.getByTestId('unlock-trigger'));
  await screen.findByRole('dialog');
});

it('offers nothing while the keychain is about to open the vault', () => {
  useLockStore.setState({ unlocked: false, autoUnlocking: true });
  openScreen(<IdentityMenu />);
  expect(menu()).toBeDefined();
  expect(screen.queryByTestId('locked-callout')).toBeNull();
  act(() => useLockStore.setState({ autoUnlocking: false }));
  expect(screen.getByTestId('locked-callout')).toBeDefined();
});

it('is not there before there is a vault', () => {
  useLockStore.setState({ unlocked: false, vaultStatus: NO_VAULT });
  openScreen(<IdentityMenu />);
  expect(screen.queryByTestId('identity-menu')).toBeNull();
});

it('does not say that there is nobody when the identities could not be read', async () => {
  playCore({ list_identities: () => [], list_identities_labeled: () => [] });
  const { unmount } = openScreen(<IdentityMenu />);
  await waitFor(() => expect(callsOf('list_identities')).toHaveLength(1));
  const nobody = active();
  unmount();
  playCore({
    list_identities: () => {
      throw { code: 'vault-corrupt', message: 'x' };
    },
    list_identities_labeled: () => [],
  });
  openScreen(<IdentityMenu />);
  await waitFor(() => expect(active()).not.toBe(nobody));
});
