// @vitest-environment jsdom

// The list of drafts, and the way from it to the composer.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type { DraftDto } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { DraftsView } from './drafts-view';
import { useComposeStore } from '../stores/compose-store';
import { useRouteStore } from '../stores/route-store';
import { resetComposer } from '../test-support/composer';
import { answer, callsOf, deferred } from '../test-support/core';
import { openScreen } from '../test-support/screen';

const form = () => useComposeStore.getState();

const FIELDS = {
  files: [],
  merkle: { is_on: false, text: '', hash_each_line: false, upload_manifest: true, files: [] },
  mode: 'public',
  seal_to_self: true,
  recipients: [],
  scheme_preference: 'mlkem768x25519',
  sign: true,
  author: null,
  supersedes_tx: 'ab'.repeat(32),
};
const LOADED = { fields: FIELDS, files: [], publication_id: null, updated_at: '1760000000' };

function draftFor(id: string, overrides: Partial<DraftDto> = {}): DraftDto {
  return {
    id,
    kind: 'public',
    mode: 'public',
    files: ['plan.pdf'],
    leaf_count: 0,
    recipient_count: 0,
    contacts: [],
    seal_to_self: true,
    updated_at: '1760000000',
    ...overrides,
  };
}

let drafts: DraftDto[];

beforeEach(() => {
  resetComposer();
  useRouteStore.setState({ route: 'drafts' });
  drafts = [draftFor('d')];
  answer({ draft_list: () => drafts, draft_load: () => LOADED });
});
afterEach(cleanup);

it('names a draft by its files, and says who could read what it publishes', async () => {
  const sealed = { kind: 'sealed', mode: 'people' } as const;
  drafts = [
    draftFor('files', { files: ['plan.pdf', 'terms.docx', 'a', 'b'] }),
    draftFor('known', { ...sealed, recipient_count: 3, contacts: ['Ada', 'Mei'] }),
    draftFor('unknown', { ...sealed, recipient_count: 2 }),
    draftFor('nobody', { ...sealed, files: [] }),
  ];
  openScreen(<DraftsView />);
  const said = (id: string): string => screen.getByTestId(`draft-row-${id}`).textContent ?? '';
  await screen.findByTestId('draft-row-files');
  expect(said('files')).toContain('plan.pdf');
  expect(said('known')).toContain('Ada, Mei');
  expect(said('unknown')).toContain('2');
  expect(said('nobody')).not.toContain('0');
});

it('opens a draft in the composer', async () => {
  openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('draft-open'));
  await waitFor(() => expect(useRouteStore.getState().route).toBe('compose'));
  expect(form()).toMatchObject({ draftId: 'd', supersedesTx: FIELDS.supersedes_tx });
});

it('goes nowhere with one that did not open', async () => {
  const slow = deferred<unknown>();
  answer({ draft_load: () => slow.promise });
  openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('draft-open'));
  await waitFor(() => expect(callsOf('draft_load')).toHaveLength(1));
  // The user has begun something else in the meantime.
  form().setSupersedesTx('cd'.repeat(32));
  slow.resolve(LOADED);
  await new Promise((resolve) => setTimeout(resolve));
  expect(useRouteStore.getState().route).toBe('drafts');
  expect(form().supersedesTx).toBe('cd'.repeat(32));
});

it('says why a draft did not open', async () => {
  const refuse = (): never => {
    throw { code: 'db-error', message: '' };
  };
  answer({ draft_load: refuse });
  openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('draft-open'));
  expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
  expect(useRouteStore.getState().route).toBe('drafts');

  // It is not there any more, and the list is read again without it.
  drafts = [];
  answer({ draft_load: () => null });
  fireEvent.click(screen.getByTestId('draft-open'));
  await waitFor(() => expect(screen.queryByTestId('draft-open')).toBeNull());
  expect(screen.getAllByTestId('toast')).toHaveLength(2);
});

it('does not take the user back who has gone elsewhere meanwhile', async () => {
  const slow = deferred<unknown>();
  answer({ draft_load: () => slow.promise });
  const { unmount } = openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('draft-open'));
  await waitFor(() => expect(callsOf('draft_load')).toHaveLength(1));
  useRouteStore.setState({ route: 'sent' });
  unmount();
  slow.resolve(LOADED);
  await waitFor(() => expect(form().draftId).toBe('d'));
  await new Promise((resolve) => setTimeout(resolve));
  expect(useRouteStore.getState().route).toBe('sent');
});

it('deletes a draft at once, and gives it back with all that was in it', async () => {
  answer({
    draft_delete: () => {
      drafts = [];
      return null;
    },
    draft_put_back: ({ id }: { id: string }) => {
      drafts = [draftFor(id)];
      return null;
    },
  });
  openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('action-delete'));
  await screen.findByTestId('drafts-empty');
  const toast = await screen.findByTestId('toast');
  fireEvent.click(toast.querySelector('button')!);
  await screen.findByTestId('draft-row-d');
  expect(callsOf('draft_put_back')).toEqual([
    { id: 'd', fields: FIELDS, updatedAt: LOADED.updated_at },
  ]);
});

it('keeps a draft that could not be deleted, and says so', async () => {
  answer({
    draft_delete: () => {
      throw { code: 'db-error', message: 'x' };
    },
  });
  openScreen(<DraftsView />);
  fireEvent.click(await screen.findByTestId('action-delete'));
  expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
  expect(screen.getByTestId('draft-row-d')).toBeDefined();
});

it('says that the drafts could not be read, and reads them again on request', async () => {
  answer({
    draft_list: () => {
      throw { code: 'db-error', message: 'x' };
    },
  });
  openScreen(<DraftsView />);
  await screen.findByTestId('drafts-failed');
  // That there are none is not known.
  expect(screen.queryByTestId('drafts-empty')).toBeNull();
  answer({ draft_list: () => drafts });
  fireEvent.click(screen.getByTestId('drafts-retry'));
  await screen.findByTestId('draft-row-d');
  expect(screen.queryByTestId('drafts-failed')).toBeNull();
});
