// The state of the feed on the screen: what the core said last.

import { beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useSyncStore } from './sync';
import { callsOf, listenerCount, playCore, say } from '../test-support/core';
import { syncStatus } from '../test-support/sync-status';

const shown = () => useSyncStore.getState().status;

beforeEach(() => {
  useSyncStore.setState({ status: null });
});

it('shows the status, and what the core says of it until it is stopped', async () => {
  playCore({ sync_status: () => syncStatus({ mirrored_count: '1' }) });
  const stop = useSyncStore.getState().follow();
  await vi.waitFor(() => expect(shown()?.mirrored_count).toBe('1'));

  // Another gateway is active now.
  const another = syncStatus({ provider_id: 'provider-2', mirrored_count: '0' });
  say('sync-status-changed', another);
  expect(shown()).toEqual(another);

  stop();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));
  say('sync-status-changed', syncStatus());
  expect(shown()).toEqual(another);
});

it('has the feed read now', async () => {
  playCore();
  await useSyncStore.getState().triggerSync();
  expect(callsOf('trigger_sync')).toHaveLength(1);
});
