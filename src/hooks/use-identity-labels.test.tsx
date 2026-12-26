// @vitest-environment jsdom

// The labels of the identities are as secret as what the vault holds, so a lock takes
// them out of the memory of the window, also those that were still being read.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { IdentityLabelDto } from '../bindings';
import { useLockStore } from '../stores/lock-store';
import { answer, deferred, playCore } from '../test-support/core';
import { TestIntlProvider } from '../test-support/intl';
import { lockedAfter, openStatus } from '../test-support/lock-status';
import { useIdentityLabels } from './use-identity-labels';

const LABELS: IdentityLabelDto[] = [{ identity_id: 'a', label: 'at work' }];

function read() {
  const client = new QueryClient();
  const { result } = renderHook(() => useIdentityLabels(), {
    wrapper: ({ children }) => (
      <TestIntlProvider>
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      </TestIntlProvider>
    ),
  });
  const kept = () =>
    JSON.stringify(
      client
        .getQueryCache()
        .getAll()
        .map((q) => q.state.data),
    );
  return { result, kept };
}

const { applyStatus } = useLockStore.getState();
const lock = () => act(() => applyStatus(lockedAfter(useLockStore.getState())));

it('keeps no label after a lock', async () => {
  playCore({ list_identities_labeled: () => LABELS });
  applyStatus(openStatus('both'));
  const { result, kept } = read();
  await waitFor(() => expect(result.current.nameFor('a', 0)).toBe('at work'));
  lock();
  expect(result.current.nameFor('a', 0)).not.toBe('at work');
  await waitFor(() => expect(kept()).not.toContain('at work'));
});

it('does not take in labels that come after the lock', async () => {
  useLockStore.setState(useLockStore.getInitialState(), true);
  const reading = deferred<IdentityLabelDto[]>();
  playCore({ list_identities_labeled: () => reading.promise });
  applyStatus(openStatus('both'));
  const { result, kept } = read();
  await waitFor(() => expect(useLockStore.getState().unlocked).toBe(true));
  lock();
  answer({ list_identities_labeled: () => [] });
  act(() => applyStatus(openStatus('both', { changes: 3, locks: 1 })));
  await act(async () => reading.resolve(LABELS));
  expect(result.current.nameFor('a', 0)).not.toBe('at work');
  await waitFor(() => expect(kept()).not.toContain('at work'));
});
