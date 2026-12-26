// @vitest-environment jsdom

// The strip that tells what keeps the feed from being read: when it is there, whether it
// interrupts, and what its button does.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import '../test-support/jsdom-polyfills';
import type { SyncConnectivity } from '../bindings';
import { useKeychainStore } from '../stores/keychain-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { useSyncStore } from '../stores/sync';
import { useUnlockStore } from '../stores/unlock-store';
import { answer, callsOf, deferred, playCore, say } from '../test-support/core';
import { gatewayWith } from '../test-support/gateway';
import { renderWithIntl as render } from '../test-support/intl';
import { lockedVault, openStatus } from '../test-support/lock-status';
import { syncStatus } from '../test-support/sync-status';
import { ConnectivityBanner } from './connectivity-banner';
import { UnlockDialog } from './unlock-dialog';

const strip = () => screen.queryByTestId('connectivity-banner');
const button = () => screen.getByTestId('connectivity-banner-cta');

function show(connectivity: SyncConnectivity): void {
  useSyncStore.setState({ status: syncStatus({ connectivity }) });
  render(
    <>
      <ConnectivityBanner />
      <UnlockDialog />
    </>,
  );
}

beforeEach(() => {
  playCore({ vault_status: () => lockedVault('passphrase') });
  useLockStore.setState(useLockStore.getInitialState(), true);
  useSyncStore.setState({ status: null });
  useKeychainStore.setState({ isWithheld: false, isAsking: false });
  useProviderStore.setState({ providers: [] });
  useUnlockStore.setState({ isOpen: false });
  useRouteStore.setState({ route: 'inbox' });
});
afterEach(cleanup);

it('is not there while all is well, or before anything is known', () => {
  render(<ConnectivityBanner />);
  expect(strip()).toBeNull();
  // Null also where the feed is not read at all: the reading is switched off, or there is
  // no provider.
  for (const connectivity of [null, 'online'] as const) {
    act(() => useSyncStore.setState({ status: syncStatus({ connectivity }) }));
    expect(strip()).toBeNull();
  }
});

it.each(['offline', 'needs_unlock'] as const)('tells of %s without interrupting', (verdict) => {
  show(verdict);
  expect(strip()?.getAttribute('role')).toBe('status');
});

it.each(['key_missing', 'key_unavailable', 'key_rejected', 'not_stored', 'degraded'] as const)(
  'interrupts with %s',
  (verdict) => {
    show(verdict);
    expect(strip()?.getAttribute('role')).toBe('alert');
  },
);

it('has no button when there is nothing to do', () => {
  show('offline');
  expect(screen.queryByTestId('connectivity-banner-cta')).toBeNull();
});

it.each(['key_missing', 'key_rejected', 'degraded'] as const)(
  'leads from %s to the settings of the gateway',
  (verdict) => {
    show(verdict);
    fireEvent.click(button());
    expect(useRouteStore.getState().route).toBe('settings');
  },
);

it('has the feed read again when it could not be kept', () => {
  show('not_stored');
  fireEvent.click(button());
  expect(callsOf('trigger_sync')).toHaveLength(1);
});

it('has the user asked for the keychain again, once at a time', async () => {
  const asked = deferred<null>();
  answer({ ask_keychain_again: () => asked.promise });
  show('key_unavailable');
  fireEvent.click(button());
  fireEvent.click(button());
  expect(callsOf('ask_keychain_again')).toHaveLength(1);
  await act(async () => asked.resolve(null));
  fireEvent.click(button());
  expect(callsOf('ask_keychain_again')).toHaveLength(2);
});

it('tells of a withheld key also where the feed is read without one', async () => {
  const stop = useKeychainStore.getState().follow();
  useProviderStore.setState({ providers: [gatewayWith()] });
  show('online');
  await waitFor(() => expect(callsOf('keys_withheld')).toHaveLength(1));
  expect(strip()).toBeNull();
  act(() => say('keys-withheld-changed', true));
  expect(strip()?.dataset['state']).toBe('key_unavailable');
  expect(strip()?.getAttribute('role')).toBe('alert');
  // Without a key there is none to be let in for.
  act(() => useProviderStore.setState({ providers: [gatewayWith({ has_key: false })] }));
  expect(strip()).toBeNull();
  act(() => useProviderStore.setState({ providers: [gatewayWith()] }));
  act(() => say('keys-withheld-changed', false));
  expect(strip()).toBeNull();
  stop();
});

it('offers to unlock a vault without which the gateway gives nothing, until it is open', async () => {
  show('needs_unlock');
  fireEvent.click(button());
  await screen.findByTestId('unlock-dialog');
  act(() => useLockStore.getState().applyStatus(openStatus('passphrase')));
  await waitFor(() => expect(screen.queryByTestId('unlock-dialog')).toBeNull());
  // The core reads the feed anew; the last verdict is of the time before.
  expect(strip()).toBeNull();
});

it('keeps the window for the passphrase when the verdict changes meanwhile', async () => {
  show('needs_unlock');
  fireEvent.click(button());
  const typed = await screen.findByTestId<HTMLInputElement>('unlock-passphrase-input');
  fireEvent.change(typed, { target: { value: 'half a pass' } });
  act(() => useSyncStore.setState({ status: syncStatus({ connectivity: 'online' }) }));
  expect(strip()).toBeNull();
  expect(screen.getByTestId<HTMLInputElement>('unlock-passphrase-input').value).toBe('half a pass');
});
