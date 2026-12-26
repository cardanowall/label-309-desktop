// @vitest-environment jsdom

// The first steps, against a core that the test plays: what is done, what is next, and that
// each step can be done right here.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { ProviderDto_Serialize } from '../bindings';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { backupWith, takenWith } from '../test-support/backup';
import { answer, callsOf, playCore, say } from '../test-support/core';
import { gatewayWith } from '../test-support/gateway';
import { lockedVault, NO_VAULT, openStatus } from '../test-support/lock-status';
import { openScreen, typeInto } from '../test-support/screen';
import { RestoreDialog } from './backup/restore-dialog';
import { GetStartedView } from './get-started-view';
import { useAppBootstrap } from '../hooks/use-app-bootstrap';

const IDENTITY = {
  identity_id: 'id-0',
  ed25519_pub: 'ab'.repeat(32),
  x25519_pub: '11'.repeat(32),
  xwing_pub: '22'.repeat(32),
  fingerprint: 'ab'.repeat(32),
  age_recipient: 'age1x',
  age1pqc_recipient: 'age1pqc1x',
  archived: false,
  created_at: '0',
};

function show({
  vault,
  identities = 0,
  gateway = null,
  ui = <GetStartedView />,
}: {
  readonly vault: 'none' | 'closed' | 'open';
  readonly identities?: number;
  readonly gateway?: ProviderDto_Serialize | null;
  readonly ui?: ReactElement;
}): void {
  const gateways = gateway === null ? [] : [gateway];
  playCore({
    list_identities: () => Array.from({ length: identities }, () => IDENTITY),
    list_providers: () => gateways,
    add_provider: () => gatewayWith({ has_key: false }),
    set_provider_key: () => gatewayWith(),
  });
  const vaultStatus = vault === 'none' ? NO_VAULT : lockedVault('passphrase');
  useLockStore.setState({ ...useLockStore.getInitialState(), vaultStatus }, true);
  if (vault === 'open') useLockStore.getState().applyStatus(openStatus('passphrase'));
  useProviderStore.setState(
    { ...useProviderStore.getInitialState(), providers: gateways, active: gateway, hydrated: true },
    true,
  );
  useRouteStore.setState({ route: 'get-started' });
  openScreen(ui);
}

// With what the window has beside every screen.
function Window(): ReactElement {
  useAppBootstrap();
  return (
    <>
      <GetStartedView />
      <RestoreDialog />
    </>
  );
}

const STEPS = ['vault', 'identity', 'provider', 'apiKey'];
const states = () =>
  STEPS.map((id) => screen.getByTestId(`get-started-step-${id}`).dataset['stepState']);
const click = (id: string) => fireEvent.click(screen.getByTestId(id));

afterEach(cleanup);

it('begins with the vault, and an identity can only follow it', async () => {
  show({ vault: 'none' });
  expect(states()).toEqual(['current', 'pending', 'pending', 'pending']);
  expect(screen.queryByTestId('identity-generate')).toBeNull();
  expect(screen.queryByTestId('get-started-identity-action')).toBeNull();
  click('get-started-vault-action');
  expect(await screen.findByTestId('create-vault-form')).not.toBeNull();
});

describe('the identity', () => {
  it('is made here while the vault is open', () => {
    show({ vault: 'open' });
    expect(states()[1]).toBe('current');
    expect(screen.queryByTestId('identity-generate')).not.toBeNull();
  });

  it('waits for a vault that is closed, which can be opened here', async () => {
    show({ vault: 'closed' });
    expect(screen.queryByTestId('identity-generate')).toBeNull();
    click('get-started-identity-action');
    expect(await screen.findByTestId('unlock-form')).not.toBeNull();
  });
});

describe('the gateway', () => {
  it('is connected here', async () => {
    show({ vault: 'open', identities: 1 });
    click('get-started-provider-action');
    typeInto('gateway-address', 'https://gateway.example/api/v1');
    fireEvent.submit(screen.getByTestId('gateway-form'));
    await waitFor(() => expect(screen.queryByTestId('gateway-form')).toBeNull());
    expect(callsOf('add_provider')).toHaveLength(1);
    expect(useRouteStore.getState().route).toBe('get-started');
  });

  it('takes its key here, once it is there', async () => {
    show({ vault: 'open' });
    expect(screen.queryByTestId('get-started-apiKey-action')).toBeNull();
    act(() => {
      const gateway = gatewayWith({ has_key: false });
      useProviderStore.setState({ providers: [gateway], active: gateway });
    });
    click('get-started-apiKey-action');
    typeInto('gateway-key', 'sk-secret');
    fireEvent.submit(screen.getByTestId('gateway-key-form'));
    await waitFor(() => expect(screen.queryByTestId('gateway-key-form')).toBeNull());
    expect(callsOf('set_provider_key')).toEqual([{ id: 'g-1', key: 'sk-secret' }]);
  });
});

it('is over without the key, for that is needed only to publish', async () => {
  show({ vault: 'open', identities: 1, gateway: gatewayWith({ has_key: false }) });
  await screen.findByTestId('get-started-all-set');
  expect(states()).toEqual(['done', 'done', 'done', 'current']);
  click('get-started-compose-action');
  expect(useRouteStore.getState().route).toBe('compose');
});

it('a backup that brings all of it is followed to its end', async () => {
  show({ vault: 'open', ui: <Window /> });
  answer({
    choose_archive: () => ({ id: 1, name: 'mine.cwbackup', folder: '/' }),
    open_archive: () => backupWith({ identities: { total: 1, new: 1 } }),
    import_archive: () => {
      say('archive-taken');
      return takenWith({ identities: 1 });
    },
    lock_status: () => openStatus('passphrase'),
    draft_list: () => [],
    list_contacts: () => [],
    publications_list: () => [],
  });
  click('backup-restore-open');
  await screen.findByTestId('backup-open-form');
  typeInto('backup-passphrase', 'the passphrase');
  fireEvent.submit(screen.getByTestId('backup-open-form'));
  await screen.findByTestId('backup-preview');
  answer({ list_identities: () => [IDENTITY], list_providers: () => [gatewayWith()] });
  click('backup-take-over');
  // There is nothing left to begin with, and what came is still on the screen.
  expect(await screen.findByTestId('get-started-all-set')).toBeTruthy();
  expect(screen.getByTestId('backup-restored')).toBeTruthy();
  expect(screen.queryByTestId('backup-restore-open')).toBeNull();
});
