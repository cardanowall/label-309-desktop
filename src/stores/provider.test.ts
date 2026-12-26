// The gateways of the panel while their list is read again and again.

import { beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useChangesStore } from './changes-store';
import { useLockStore } from './lock-store';
import { selectBalance, useProviderStore } from './provider';
import type { ProviderDto_Serialize } from '../bindings';
import { callsOf, deferred, listenerCount, playCore, say } from '../test-support/core';

function provider(id: string, is_active: boolean): ProviderDto_Serialize {
  return {
    id,
    label: id,
    base_url: `https://${id}.example/api/v1`,
    has_key: false,
    account: 'account-1',
    is_active,
    created_at: '1700000000',
    probe: null,
    health: null,
  };
}

beforeEach(() => {
  useProviderStore.setState({ providers: [], active: null, balanceByAccount: {} });
});

it('shows which gateway is active after a switch, and after one that was refused', async () => {
  let active = 'one';
  playCore({
    set_active_provider: ({ id }: { id: string }) => {
      if (id === 'gone') throw { code: 'not-found', message: '' };
      active = id;
      return provider(id, true);
    },
    list_providers: () => ['one', 'two'].map((id) => provider(id, id === active)),
  });
  const { refresh, setActive } = useProviderStore.getState();
  await refresh();
  expect(useProviderStore.getState().active?.id).toBe('one');

  expect((await setActive('two')).status).toBe('ok');
  await vi.waitFor(() => expect(useProviderStore.getState().active?.id).toBe('two'));

  expect((await setActive('gone')).status).toBe('error');
  expect(useProviderStore.getState().active?.id).toBe('two');
});

it('switches in the order of the clicks', async () => {
  const active: string[] = [];
  playCore({
    list_providers: () => [],
    set_active_provider: async ({ id }: { id: string }) => {
      // The first takes longer.
      if (id === 'one') await new Promise((resolve) => setTimeout(resolve, 5));
      active.push(id);
      return provider(id, true);
    },
  });
  const { setActive } = useProviderStore.getState();
  await Promise.all([setActive('one'), setActive('two')]);
  expect(active).toEqual(['one', 'two']);
  expect(callsOf('set_active_provider')).toHaveLength(2);
});

it('does not take the balance of the old key for that of the new one', async () => {
  const slow = deferred<unknown>();
  playCore({
    get_balance: () => slow.promise,
    list_providers: () => [{ ...provider('one', true), account: 'new' }],
  });
  const stop = useProviderStore.getState().follow();
  await vi.waitFor(() => expect(listenerCount('provider-balance-changed')).toBe(1));
  await vi.waitFor(() => expect(useProviderStore.getState().active).not.toBeNull());
  const reading = useProviderStore.getState().getBalance('one');
  say('provider-balance-changed', { account: 'new', balance_usd_micros: '5' });
  slow.resolve({ account: 'old', balance_usd_micros: '900' });
  await reading;
  expect(selectBalance(useProviderStore.getState())).toBe('5');
  stop();
});

it('does not go back to a balance that was read before the last news', async () => {
  const slow = deferred<unknown>();
  playCore({
    get_balance: () => slow.promise,
    list_providers: () => [{ ...provider('one', true), account: 'same' }],
  });
  const stop = useProviderStore.getState().follow();
  await vi.waitFor(() => expect(listenerCount('provider-balance-changed')).toBe(1));
  await vi.waitFor(() => expect(useProviderStore.getState().active).not.toBeNull());
  const reading = useProviderStore.getState().getBalance('one');
  say('provider-balance-changed', { account: 'same', balance_usd_micros: '5' });
  slow.resolve({ account: 'same', balance_usd_micros: '900' });
  await reading;
  expect(selectBalance(useProviderStore.getState())).toBe('5');
  stop();
});

it('news of one account does not keep from the user what was read of another', async () => {
  const slow = deferred<unknown>();
  playCore({
    get_balance: () => slow.promise,
    list_providers: () => [{ ...provider('one', true), account: 'mine' }],
  });
  const stop = useProviderStore.getState().follow();
  await vi.waitFor(() => expect(listenerCount('provider-balance-changed')).toBe(1));
  await vi.waitFor(() => expect(useProviderStore.getState().active).not.toBeNull());
  const reading = useProviderStore.getState().getBalance('one');
  say('provider-balance-changed', { account: 'other', balance_usd_micros: '5' });
  slow.resolve({ account: 'mine', balance_usd_micros: '900' });
  await reading;
  expect(selectBalance(useProviderStore.getState())).toBe('900');
  stop();
});

it('has the answer to what was asked last, whichever comes last', async () => {
  const [first, second, third] = [deferred<unknown>(), deferred<unknown>(), deferred<unknown>()];
  const answers = [first, second, third];
  playCore({ get_balance: () => answers.shift()!.promise, list_providers: () => [] });
  useProviderStore.setState({ active: { ...provider('one', true), account: 'asked' } });
  const read = () => useProviderStore.getState().getBalance('one');
  const balance = (balance_usd_micros: string) => ({ account: 'asked', balance_usd_micros });
  const reads = [read(), read(), read()];
  first.resolve(balance('900'));
  await reads[0];
  third.resolve(balance('5'));
  await reads[2];
  expect(selectBalance(useProviderStore.getState())).toBe('5');
  second.resolve(balance('700'));
  await reads[1];
  expect(selectBalance(useProviderStore.getState())).toBe('5');
});

it('reads the gateways again by itself when they could not be read at the start', async () => {
  vi.useFakeTimers();
  try {
    let isReadable = false;
    playCore({
      list_providers: () => {
        if (!isReadable) throw { code: 'internal', message: '' };
        return [provider('one', true)];
      },
    });
    useProviderStore.setState(useProviderStore.getInitialState(), true);
    const stop = useProviderStore.getState().follow();
    await vi.advanceTimersByTimeAsync(0);
    expect(useProviderStore.getState()).toMatchObject({ hydrated: false, isUnreadable: true });
    isReadable = true;
    await vi.advanceTimersByTimeAsync(5000);
    expect(useProviderStore.getState()).toMatchObject({ hydrated: true, isUnreadable: false });
    stop();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

it('shows no balance that was asked for before the vault was locked', async () => {
  const slow = deferred<unknown>();
  playCore({ get_balance: () => slow.promise });
  const reading = useProviderStore.getState().getBalance('one');
  useProviderStore.setState({ balanceByAccount: { other: '7' } });
  useLockStore.setState(({ locks }) => ({ locks: locks + 1 }));
  expect(useProviderStore.getState().balanceByAccount).toEqual({});
  slow.resolve({ account: 'account-1', balance_usd_micros: '5' });
  await reading;
  expect(useProviderStore.getState().balanceByAccount).toEqual({});
});

it('shows the network a gateway has now, when it changed it', async () => {
  let network = 'mainnet';
  const health = () => ({ reachable: true, network, version: null, checked_at: '1700000000' });
  playCore({ list_providers: () => [{ ...provider('one', true), health: health() }] });
  const shown = () => useProviderStore.getState().active?.health?.network;
  const stops = [useProviderStore.getState().follow(), useChangesStore.getState().follow()];
  await vi.waitFor(() => expect(shown()).toBe('mainnet'));
  await vi.waitFor(() => expect(listenerCount('records-changed')).toBe(1));
  network = 'preprod';
  say('records-changed', { another_feed: true });
  await vi.waitFor(() => expect(shown()).toBe('preprod'));
  for (const stop of stops) stop();
});
