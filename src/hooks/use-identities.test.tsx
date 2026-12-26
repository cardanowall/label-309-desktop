// @vitest-environment jsdom

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useLockStore } from '../stores/lock-store';
import { answer, playCore, say } from '../test-support/core';
import { lockedAfter, lockedStatus } from '../test-support/lock-status';
import { useIdentities } from './use-identities';

it('reads the identities again when a vault that was not open is put aside', async () => {
  playCore({ lock_status: () => lockedStatus(), list_identities: () => [{ identity_id: 'a' }] });
  useLockStore.getState().follow();
  await waitFor(() => expect(useLockStore.getState().hydrated).toBe(true));
  const client = new QueryClient();
  const { result } = renderHook(() => useIdentities(), {
    wrapper: ({ children }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    ),
  });
  await waitFor(() => expect(result.current).toHaveLength(1));

  answer({ list_identities: () => [] });
  act(() => say('lock-state-changed', lockedAfter(useLockStore.getState())));

  await waitFor(() => expect(result.current).toHaveLength(0));
});
