// @vitest-environment jsdom

// The record of a detail pane while the records around it change.

import { onlineManager } from '@tanstack/react-query';
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import type { ReactElement, ReactNode } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useRecordDetail } from './use-record-detail';
import { AppQueryClientProvider } from '../query/query-client';
import { useChangesStore } from '../stores/changes-store';
import { answer, callsOf, deferred, playCore } from '../test-support/core';

function Providers({ children }: { children: ReactNode }): ReactElement {
  return <AppQueryClientProvider>{children}</AppQueryClientProvider>;
}

function shownFor(txHash: string | null) {
  const hook = renderHook(({ tx }: { tx: string | null }) => useRecordDetail(tx), {
    wrapper: Providers,
    initialProps: { tx: txHash },
  });
  return { state: () => hook.result.current, select: (tx: string | null) => hook.rerender({ tx }) };
}

const changed = (what: 'records' | 'feed'): void =>
  act(() =>
    useChangesStore.setState(({ records, feed }) => ({
      records: records + 1,
      feed: what === 'feed' ? feed + 1 : feed,
    })),
  );

// As much of a record as the hook could mix up.
const recordIn = (tx_hash: string, num_confirmations = '6') => ({
  summary: { tx_hash, num_confirmations },
});

beforeEach(() => {
  playCore({ record_detail: ({ txHash }: { txHash: string }) => recordIn(txHash) });
});

afterEach(cleanup);

it('has the record, and reads nothing for no record', async () => {
  const { state, select } = shownFor(null);
  expect(state()).toEqual({ status: 'none', record: null });
  expect(callsOf('record_detail')).toEqual([]);

  select('tx-a');
  expect(state().status).toBe('loading');
  await waitFor(() => expect(state().status).toBe('ready'));
  expect(state().record).toEqual(recordIn('tx-a'));
});

it('keeps the record on the screen while it is read again', async () => {
  const { state } = shownFor('tx-a');
  await waitFor(() => expect(state().status).toBe('ready'));

  const answering = deferred<unknown>();
  answer({ record_detail: () => answering.promise });
  changed('records');
  expect(state().record?.summary.num_confirmations).toBe('6');
  await act(async () => answering.resolve(recordIn('tx-a', '7')));
  await waitFor(() => expect(state().record?.summary.num_confirmations).toBe('7'));
});

it('never shows one record for another, nor one of another gateway', async () => {
  const { state, select } = shownFor('tx-a');
  await waitFor(() => expect(state().status).toBe('ready'));

  select('tx-b');
  expect(state()).toEqual({ status: 'loading', record: null });
  await waitFor(() => expect(state().record?.summary.tx_hash).toBe('tx-b'));

  changed('feed');
  expect(state()).toEqual({ status: 'loading', record: null });
});

it('tells a record that is not there from one that cannot be read, and finds it later', async () => {
  answer({ record_detail: () => null });
  const { state } = shownFor('tx-a');
  await waitFor(() => expect(state().status).toBe('absent'));

  answer({
    record_detail: () => {
      throw { code: 'db-error', message: '' };
    },
  });
  changed('records');
  // It is tried once more before that is said.
  await waitFor(() => expect(state().status).toBe('failed'), { timeout: 3000 });

  answer({ record_detail: () => recordIn('tx-a') });
  changed('records');
  await waitFor(() => expect(state().status).toBe('ready'));
});

it('reads while the computer is offline, for the record is on this device', async () => {
  onlineManager.setOnline(false);
  try {
    const { state } = shownFor('tx-a');
    await waitFor(() => expect(state().status).toBe('ready'));
  } finally {
    onlineManager.setOnline(true);
  }
});
