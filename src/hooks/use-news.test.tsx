// @vitest-environment jsdom

// What happened while the user was elsewhere: the notification they clicked leads to what
// it is about, and a record that failed is told of on the other screens.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { type ReactElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useNews } from './use-news';
import type { Route } from '../routes';
import { useComposeStore } from '../stores/compose-store';
import { useInboxStore } from '../stores/inbox-store';
import { usePaletteStore } from '../stores/palette-store';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { useSentStore } from '../stores/sent-store';
import { answer, deferred, listenerCount, playCore, say } from '../test-support/core';
import { publicationDto, publishedDto } from '../test-support/publishing';
import { openScreen } from '../test-support/screen';

function Window(): ReactElement | null {
  useNews();
  return null;
}

const route = (): Route => useRouteStore.getState().route;
const selection = () => useSentStore.getState().selection;
const click = (subject: object): void => act(() => say('notification-opened', subject));
const goTo = (to: Route): void => act(() => useRouteStore.getState().navigate(to));
// Each is told of its failure once.
const change = (poeId: string, status: string, hasJustFailed: boolean): void =>
  act(() =>
    say('sent-lifecycle-changed', {
      poe_id: poeId,
      status,
      tx_hash: null,
      has_just_failed: hasJustFailed,
    }),
  );
const fail = (poeId: string): void => change(poeId, 'failed', true);

beforeEach(() => {
  playCore();
  useRouteStore.setState(useRouteStore.getInitialState());
  useSentStore.setState(useSentStore.getInitialState());
  useInboxStore.setState(useInboxStore.getInitialState());
  usePaletteStore.setState(usePaletteStore.getInitialState());
  usePublicationsStore.setState(usePublicationsStore.getInitialState());
  useComposeStore.setState(useComposeStore.getInitialState());
  openScreen(<Window />);
  goTo('settings');
});
afterEach(cleanup);

it('opens the record that came, or the Inbox when there were several', () => {
  act(() => usePaletteStore.getState().setOpen(true));
  click({ kind: 'inbox', tx_hash: 'tx-new' });
  expect(route()).toBe('inbox');
  expect(useInboxStore.getState().openTx).toBe('tx-new');
  // It would be before what is to be seen.
  expect(usePaletteStore.getState().isOpen).toBe(false);

  goTo('settings');
  act(() => useInboxStore.setState({ scope: 'dismissed', search: 'Ada' }));
  click({ kind: 'inbox', tx_hash: null });
  expect(route()).toBe('inbox');
  expect(useInboxStore.getState()).toMatchObject({ scope: 'inbox', search: '', openTx: null });
});

it('opens the record that was not published, whatever was searched for', () => {
  act(() => void useSentStore.getState().setFilter({ search: 'Ada', identity_ids: [] }));
  click({ kind: 'sent', poe_id: 'poe-1' });
  expect(route()).toBe('sent');
  expect(selection()).toEqual({ kind: 'record', rowId: 'poe-1' });
  expect(useSentStore.getState().filter.search).toBe('');
});

it('opens a publication where it can be continued, or what it has become', async () => {
  answer({
    publications_list: () => [publicationDto('pub-1')],
    publication_outcome: ({ id }: { id: string }) =>
      id === 'pub-2' ? [publishedDto('poe-2')] : id === 'pub-3' ? [] : null,
  });
  click({ kind: 'publication', id: 'pub-1' });
  await waitFor(() => expect(selection()).toEqual({ kind: 'publication', id: 'pub-1' }));
  expect(route()).toBe('sent');

  goTo('settings');
  click({ kind: 'publication', id: 'pub-2' });
  await waitFor(() => expect(selection()).toEqual({ kind: 'record', rowId: 'poe-2' }));
  expect(route()).toBe('sent');

  // Nothing was sent of this one, so there is only what was composed.
  click({ kind: 'publication', id: 'pub-3' });
  await waitFor(() => expect(route()).toBe('compose'));
});

it('does not take the user back who has gone on while it was looked for', async () => {
  const slow = deferred<unknown>();
  answer({ publications_list: () => slow.promise });
  click({ kind: 'publication', id: 'pub-1' });
  goTo('contacts');
  await act(async () => {
    slow.resolve([publicationDto('pub-1')]);
    await new Promise((resolve) => setTimeout(resolve));
  });
  expect(route()).toBe('contacts');
});

it('tells of a record that failed, and leads to it', async () => {
  change('poe-1', 'confirmed', false);
  // Its failure was told of before.
  change('poe-3', 'failed', false);
  expect(screen.queryByTestId('toast')).toBeNull();

  fail('poe-1');
  const toast = await screen.findByTestId('toast');
  expect(toast.dataset['tone']).toBe('problem');
  fireEvent.click(within(toast).getByRole('button', { name: 'Show' }));
  expect(route()).toBe('sent');
  expect(selection()).toEqual({ kind: 'record', rowId: 'poe-1' });
});

it('says nothing where the screen says it', () => {
  goTo('sent');
  act(() => useSentStore.getState().select({ kind: 'record', rowId: 'poe-1' }));
  fail('poe-1');
  expect(screen.queryByTestId('toast')).toBeNull();

  goTo('compose');
  act(() =>
    useComposeStore.setState({
      published: [{ record: publishedDto('poe-1'), kem: null }],
    }),
  );
  fail('poe-1');
  expect(screen.queryByTestId('toast')).toBeNull();
  // Another one is not in the composer.
  fail('poe-2');
  expect(screen.queryByTestId('toast')).not.toBeNull();
});

it('stops when the window is left', async () => {
  cleanup();
  await waitFor(() => expect(listenerCount('notification-opened')).toBe(0));
  expect(listenerCount('sent-lifecycle-changed')).toBe(0);
});
