// @vitest-environment jsdom

// The gateways in the settings, and the dialogs that connect them, against a core that the
// test plays.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { useEffect, type ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import type { ProviderDto_Serialize } from '../../bindings';
import { useLockStore } from '../../stores/lock-store';
import { useProviderStore } from '../../stores/provider';
import { useRouteStore } from '../../stores/route-store';
import { answer, callsOf, deferred, playCore } from '../../test-support/core';
import { lockedAfter, openStatus } from '../../test-support/lock-status';
import { answeredOn, gatewayWith, lookedAt } from '../../test-support/gateway';
import { chooseMore, openMore, openScreen, typeInto } from '../../test-support/screen';
import { GatewaySettings } from './gateways';

const WORKS = lookedAt({ conforming: true, key_rejected: false });
const refuse = (code: string) => () => {
  throw { code, message: 'x' };
};
const click = (id: string) => fireEvent.click(screen.getByTestId(id));
const stateOf = () => within(screen.getByRole('status')).getByTestId('row-state').dataset['state'];

// As in the app, where the window follows the gateways from its start.
function Followed(): ReactElement {
  useEffect(() => useProviderStore.getState().follow(), []);
  return <GatewaySettings />;
}

// Shows the gateways of a core that keeps every change that is asked of it.
async function show(...gateways: ProviderDto_Serialize[]): Promise<void> {
  let all = gateways;
  const change = (id: string, to: Partial<ProviderDto_Serialize>): ProviderDto_Serialize => {
    all = all.map((one) => (one.id === id ? { ...one, ...to } : one));
    return all.find((one) => one.id === id)!;
  };
  playCore({
    list_providers: () => all,
    add_provider: ({ input }: { input: { label: string; base_url: string } }) => {
      const added = gatewayWith({ ...input, id: 'new', has_key: false, is_active: false });
      all = [...all, added];
      return added;
    },
    update_provider: ({ id, input }: { id: string; input: Partial<ProviderDto_Serialize> }) =>
      change(id, input),
    set_provider_key: ({ id }: { id: string }) => change(id, { has_key: true }),
    clear_provider_key: ({ id }: { id: string }) => change(id, { has_key: false }),
    delete_provider: ({ id }: { id: string }) => {
      all = all.filter((one) => one.id !== id);
      return null;
    },
    set_active_provider: ({ id }: { id: string }) => {
      all = all.map((one) => ({ ...one, is_active: one.id === id }));
      return change(id, {});
    },
    probe_provider: ({ id }: { id: string }) => change(id, { probe: WORKS }).probe,
    get_balance: () => ({ account: 'account-1', balance_usd_micros: '2500000' }),
  });
  useProviderStore.setState(useProviderStore.getInitialState(), true);
  useLockStore.setState(useLockStore.getInitialState(), true);
  useLockStore.getState().applyStatus(openStatus('passphrase'));
  openScreen(<Followed />);
  await screen.findByTestId(gateways.length === 0 ? 'gateways-empty' : 'gateways');
}

// The user locks the vault.
const lock = () => {
  const store = useLockStore.getState();
  act(() => store.applyStatus(lockedAfter(store)));
};

afterEach(cleanup);

describe('what is said of a gateway', () => {
  const FAILS = { conforming: false, key_rejected: true };
  it.each([
    ['ready', { probe: WORKS, health: answeredOn('mainnet') }],
    ['unchecked', { probe: null }],
    ['noKey', { probe: WORKS, has_key: false }],
    [
      'keyUnchecked',
      { probe: lookedAt({ conforming: true, key_rejected: false, has_used_key: false }) },
    ],
    ['keyRejected', { probe: lookedAt({ conforming: true, key_rejected: true }) }],
    // Of what is no gateway it does not matter what it thinks of the key.
    ['strange', { probe: lookedAt(FAILS), health: answeredOn('mainnet') }],
    ['silent', { probe: lookedAt(FAILS), health: null }],
  ])('%s', async (state, gateway: Partial<ProviderDto_Serialize>) => {
    await show(gatewayWith(gateway));
    expect(stateOf()).toBe(state);
  });

  it('its balance, when there is a key to ask for it with', async () => {
    await show(gatewayWith());
    await screen.findByTestId('gateway-balance');
    cleanup();
    await show(gatewayWith({ has_key: false }));
    expect(callsOf('get_balance')).toEqual([]);
    expect(screen.queryByTestId('gateway-balance')).toBeNull();
  });

  it('its balance is seen while the vault is open', async () => {
    await show(gatewayWith());
    await screen.findByTestId('gateway-balance');
    lock();
    expect(screen.queryByTestId('gateway-balance')).toBeNull();
    const asked = callsOf('get_balance').length;
    const { changes, locks } = useLockStore.getState();
    act(() =>
      useLockStore
        .getState()
        .applyStatus(openStatus('passphrase', { changes: changes + 1, locks })),
    );
    await screen.findByTestId('gateway-balance');
    expect(callsOf('get_balance')).toHaveLength(asked + 1);
  });

  it('that the list of them cannot be read, until it can', async () => {
    await show();
    answer({ list_providers: refuse('internal') });
    act(() => useProviderStore.setState({ hydrated: false }));
    await act(() => useProviderStore.getState().refresh());
    screen.getByTestId('gateways-unreadable');
    answer({ list_providers: () => [gatewayWith()] });
    click('gateways-read-again');
    await screen.findByTestId('gateways');
  });

  it('that it is on a test network, for its records are not those of the main one', async () => {
    await show(gatewayWith({ probe: WORKS, health: answeredOn('preprod') }));
    expect(screen.getByTestId('gateway-test-network').dataset['network']).toBe('preprod');
    cleanup();
    await show(gatewayWith({ probe: WORKS, health: answeredOn('mainnet') }));
    expect(screen.queryByTestId('gateway-test-network')).toBeNull();
  });
});

describe('what can be done with a gateway', () => {
  it('it is chosen, and the one before it is not any more', async () => {
    await show(gatewayWith(), gatewayWith({ id: 'g-2', account: 'account-2', is_active: false }));
    click('gateway-choose');
    await waitFor(() => expect(screen.getByTestId('gateway-g-2').dataset['chosen']).toBe('true'));
    expect(screen.getByTestId('gateway-g-1').dataset['chosen']).toBe('false');
  });

  it('it is looked at again, and it is said that this goes on', async () => {
    await show(gatewayWith({ probe: lookedAt({ conforming: false, key_rejected: false }) }));
    const looking = deferred<typeof WORKS>();
    answer({ probe_provider: () => looking.promise });
    chooseMore('gateway-look');
    await waitFor(() => expect(stateOf()).toBe('looking'));
    answer({ list_providers: () => [gatewayWith({ probe: WORKS })] });
    looking.resolve(WORKS);
    await waitFor(() => expect(stateOf()).toBe('ready'));
  });

  it('its key is taken away', async () => {
    await show(gatewayWith({ probe: WORKS }));
    chooseMore('gateway-remove-key');
    await waitFor(() => expect(stateOf()).toBe('noKey'));
    openMore();
    expect(screen.queryByTestId('action-gateway-remove-key')).toBeNull();
  });

  it('it is removed', async () => {
    await show(gatewayWith());
    chooseMore('gateway-remove');
    expect(await screen.findByTestId('gateways-empty')).not.toBeNull();
  });

  it('it stays while something is being published through it, and where to is said', async () => {
    await show(gatewayWith());
    answer({ delete_provider: refuse('gateway-in-use') });
    chooseMore('gateway-remove');
    const problem = await screen.findByTestId('gateway-change-problem');
    expect(problem.dataset['errorCode']).toBe('gateway-in-use');
    fireEvent.click(within(screen.getByTestId('gateway-g-1')).getByTestId('gateway-to-sent'));
    expect(useRouteStore.getState().route).toBe('sent');
  });

  it('what the user did not confirm is no error', async () => {
    await show(gatewayWith());
    answer({ delete_provider: refuse('confirmation-denied') });
    chooseMore('gateway-remove');
    await waitFor(() => expect(callsOf('delete_provider')).toHaveLength(1));
    await Promise.resolve();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByTestId('gateway-g-1')).not.toBeNull();
  });
});

describe('connecting a gateway', () => {
  const connect = (key?: string): void => {
    click('gateway-add');
    typeInto('gateway-address', ' https://new.example/api/v1 ');
    if (key !== undefined) typeInto('gateway-key', key);
    fireEvent.submit(screen.getByTestId('gateway-form'));
  };

  it('takes no more than its address, and is called by its host then', async () => {
    await show();
    connect();
    expect(await screen.findByTestId('gateway-new')).not.toBeNull();
    expect(screen.queryByTestId('gateway-form')).toBeNull();
    expect(callsOf('add_provider')).toEqual([
      { input: { label: 'new.example', base_url: 'https://new.example/api/v1' } },
    ]);
    expect(callsOf('set_provider_key')).toEqual([]);
  });

  it('keeps the key that came with it', async () => {
    await show();
    connect('sk-secret');
    await screen.findByTestId('gateway-new');
    await waitFor(() => expect(screen.queryByTestId('gateway-form')).toBeNull());
    expect(callsOf('set_provider_key')).toEqual([{ id: 'new', key: 'sk-secret' }]);
  });

  it('asks for the key again when it was not kept, and connects nothing twice', async () => {
    await show();
    answer({ set_provider_key: refuse('keychain-unavailable') });
    connect('sk-secret');
    await screen.findByTestId('gateway-key-form');
    expect(screen.getByTestId('gateway-problem').dataset['errorCode']).toBe('keychain-unavailable');
    expect((screen.getByTestId('gateway-key') as HTMLInputElement).value).toBe('');

    answer({ set_provider_key: () => gatewayWith({ id: 'new' }) });
    typeInto('gateway-key', 'sk-secret');
    fireEvent.submit(screen.getByTestId('gateway-key-form'));
    await waitFor(() => expect(screen.queryByTestId('gateway-key-form')).toBeNull());
    expect(callsOf('add_provider')).toHaveLength(1);
  });

  it('keeps no key for who has closed the form meanwhile', async () => {
    await show();
    const adding = deferred<unknown>();
    answer({ add_provider: () => adding.promise });
    connect('sk-secret');
    fireEvent.keyDown(screen.getByTestId('gateway-form'), { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('gateway-form')).toBeNull());
    adding.resolve(gatewayWith({ id: 'new' }));
    await new Promise((resolve) => setTimeout(resolve));
    expect(callsOf('set_provider_key')).toEqual([]);
  });

  it('has no key in it any more once the vault is locked', async () => {
    await show();
    click('gateway-add');
    typeInto('gateway-key', 'sk-secret');
    lock();
    expect((screen.getByTestId('gateway-key') as HTMLInputElement).value).toBe('');
  });

  it('says why the core did not take the address, and leaves it there', async () => {
    await show();
    answer({ add_provider: refuse('gateway-address-invalid') });
    connect('sk-secret');
    const problem = await screen.findByTestId('gateway-problem');
    expect(problem.dataset['errorCode']).toBe('gateway-address-invalid');
    expect((screen.getByTestId('gateway-address') as HTMLInputElement).value).toContain('new.');
    expect(callsOf('set_provider_key')).toEqual([]);
  });

  it.each([
    ['https://gateway.example/api/v1', true, false],
    ['http://localhost:3000/api/v1', true, false],
    ['http://127.0.0.1:3000/api/v1', true, false],
    ['http://[::1]:3000/api/v1', true, false],
    // Others on the network could read the key, at home as well as further away.
    ['http://192.168.1.5:3000/api/v1', true, true],
    ['http://gateway.example/api/v1', true, true],
    ['ftp://gateway.example/api/v1', false, false],
    ['gateway.example', false, false],
  ])('looks at the address %s', async (address, isTaken, isWarnedOf) => {
    await show();
    click('gateway-add');
    typeInto('gateway-address', address);
    fireEvent.blur(screen.getByTestId('gateway-address'));
    expect((screen.getByTestId('gateway-save') as HTMLButtonElement).disabled).toBe(!isTaken);
    expect(screen.queryByTestId('gateway-address-problem') === null).toBe(isTaken);
    expect(screen.queryByTestId('gateway-unencrypted') !== null).toBe(isWarnedOf);
  });
});

describe('changing how a gateway is connected', () => {
  it('begins with the name and address that it has', async () => {
    await show(gatewayWith());
    chooseMore('gateway-edit');
    typeInto('gateway-name', 'Home');
    fireEvent.submit(screen.getByTestId('gateway-form'));
    await waitFor(() => expect(screen.queryByTestId('gateway-form')).toBeNull());
    expect(callsOf('update_provider')).toEqual([
      { id: 'g-1', input: { label: 'Home', base_url: 'https://gateway.example/api/v1' } },
    ]);
  });

  it.each([
    ['another path', 'https://gateway.example/api/v2', true, false],
    ['another host', 'https://other.example/api/v1', true, true],
    ['another port', 'https://gateway.example:8443/api/v1', true, true],
    ['no key to lose', 'https://other.example/api/v1', false, false],
  ])('says that its key will be gone: %s', async (_case, address, hasKey, isWarnedOf) => {
    await show(gatewayWith({ has_key: hasKey }));
    chooseMore('gateway-edit');
    typeInto('gateway-address', address);
    expect(screen.queryByTestId('gateway-loses-key') !== null).toBe(isWarnedOf);
  });

  it('offers a key where there is none', async () => {
    await show(gatewayWith({ has_key: false, probe: WORKS }));
    click('gateway-key-offer');
    typeInto('gateway-key', 'sk-secret');
    fireEvent.submit(screen.getByTestId('gateway-key-form'));
    await waitFor(() => expect(stateOf()).toBe('ready'));
    expect(callsOf('set_provider_key')).toEqual([{ id: 'g-1', key: 'sk-secret' }]);
  });

  it.each([
    ['confirmation-denied', 'status'],
    ['gateway-not-encrypted', 'alert'],
  ])('says that a key was not kept: %s', async (code, role) => {
    await show(gatewayWith({ has_key: false }));
    answer({ set_provider_key: refuse(code) });
    click('gateway-key-offer');
    typeInto('gateway-key', 'sk-secret');
    fireEvent.submit(screen.getByTestId('gateway-key-form'));
    const problem = await screen.findByTestId('gateway-problem');
    expect(problem.dataset['errorCode']).toBe(code);
    expect(problem.getAttribute('role')).toBe(role);
    // It has to be typed again.
    expect((screen.getByTestId('gateway-key') as HTMLInputElement).value).toBe('');
  });
});
