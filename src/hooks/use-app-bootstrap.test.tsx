// @vitest-environment jsdom

// The one place where the window begins to listen to the core. React mounts everything
// twice in development, so this pins down that afterwards the core has each listener
// once, and none when the window is gone.

import { QueryClient, QueryClientProvider, useQuery } from '@tanstack/react-query';
import { act, cleanup, render, screen } from '@testing-library/react';
import { StrictMode, type ReactElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useAppBootstrap } from './use-app-bootstrap';
import { IDENTITIES_QUERY_KEY } from './use-identities';
import { useInboxStore } from '../stores/inbox-store';
import { useSyncStore } from '../stores/sync';
import {
  answer,
  callsOf,
  deferred,
  heardEvents,
  listenerCount,
  listening,
  playCore,
  say,
} from '../test-support/core';
import { lockedStatus } from '../test-support/lock-status';
import { syncStatus } from '../test-support/sync-status';

function Window(): ReactElement {
  useAppBootstrap();
  const { data } = useQuery({ queryKey: IDENTITIES_QUERY_KEY, queryFn: () => readIdentities() });
  return <div data-testid="identities">{data?.join()}</div>;
}

const readIdentities = vi.fn((): string[] | Promise<string[]> => []);

let client: QueryClient;

function App(): ReactElement {
  return (
    <QueryClientProvider client={client}>
      <Window />
    </QueryClientProvider>
  );
}

beforeEach(() => {
  client = new QueryClient();
  readIdentities.mockReset().mockReturnValue([]);
  playCore({
    inbox_unread_count: () => 4,
    sync_status: () => syncStatus(),
    lock_status: () => lockedStatus(),
    publications_list: () => [],
    list_providers: () => [],
    list_contacts: () => [],
    draft_list: () => [],
  });
});

afterEach(cleanup);

it('listens for everything once, however often it is mounted, and stops with the window', async () => {
  // Without the double mount, as in a release.
  const single = render(<App />);
  await vi.waitFor(() => expect(useInboxStore.getState().unreadCount).toBe(4));
  await vi.waitFor(() => expect(useSyncStore.getState().status).not.toBeNull());
  await new Promise((resolve) => setTimeout(resolve));
  const once = new Map(heardEvents().map((event) => [event, listenerCount(event)]));
  // The changes of the core have one listener, and the stores hear of them from it.
  for (const event of ['records-changed', 'inbox-changed']) {
    expect(once.get(event)).toBe(1);
  }
  // This one goes to the composer as well, which shows what is in it.
  expect(once.get('sent-lifecycle-changed')).toBe(2);
  for (const event of ['publications-changed', 'publication-answered']) {
    expect(once.get(event)).toBe(1);
  }
  for (const event of ['provider-balance-changed', 'provider-probe-changed']) {
    expect(once.get(event)).toBe(1);
  }
  single.unmount();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));

  const double = render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
  const heard = () => new Map(heardEvents().map((event) => [event, listenerCount(event)]));
  await vi.waitFor(() => expect(heard()).toEqual(once));
  await new Promise((resolve) => setTimeout(resolve));
  expect(heard()).toEqual(once);
  say('sync-status-changed', syncStatus({ mirrored_count: '77' }));
  expect(useSyncStore.getState().status?.mirrored_count).toBe('77');

  double.unmount();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));
});

it('stops hearing the core at once, whatever has still to be answered', async () => {
  const slow = deferred<unknown>();
  answer({ lock_status: () => slow.promise, list_providers: () => slow.promise });
  const app = render(<App />);
  await vi.waitFor(() => expect(callsOf('lock_status')).toHaveLength(1));
  app.unmount();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));
});

it('follows the rest when one thing of the core cannot be heard', async () => {
  const listen = vi.spyOn(listening, 'listen').mockImplementationOnce(async () => {
    throw new Error('no such event');
  });
  const app = render(<App />);
  await vi.waitFor(() => expect(callsOf('lock_status').length).toBeGreaterThan(0));
  expect(listenerCount()).toBeGreaterThan(5);
  app.unmount();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));
  listen.mockRestore();
});

it('reads anew what came with a backup, whatever screen the user is on', async () => {
  const app = render(<App />);
  await vi.waitFor(() => expect(listenerCount('archive-taken')).toBeGreaterThan(0));
  await vi.waitFor(() => expect(readIdentities).toHaveBeenCalled());
  await new Promise((resolve) => setTimeout(resolve));
  const reads = () => [
    callsOf('list_contacts').length,
    callsOf('list_providers').length,
    callsOf('draft_list').length,
    readIdentities.mock.calls.length,
  ];
  const before = reads();
  say('archive-taken');
  await vi.waitFor(() => expect(reads()).toEqual(before.map((count) => count + 1)));
  app.unmount();
});

it('does not take what was read before a backup came for what came with it', async () => {
  const before = deferred<string[]>();
  readIdentities.mockReturnValueOnce(before.promise).mockReturnValue(['Ada', 'Ben']);
  render(<App />);
  await vi.waitFor(() => expect(listenerCount('archive-taken')).toBeGreaterThan(0));
  say('archive-taken');
  await act(async () => before.resolve(['Ada']));
  const shown = screen.getByTestId('identities');
  await vi.waitFor(() => expect(shown.textContent).toBe('Ada,Ben'));
});
