// @vitest-environment jsdom

// What an identity is called is in the vault, so it is asked for only while that is open.
// The keys are public and are there at any time.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type { IdentityProjection } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { IdentitiesView } from './identities-view';
import { useChangesStore } from '../stores/changes-store';
import { useLockStore } from '../stores/lock-store';
import { answer, callsOf, playCore } from '../test-support/core';
import { menuOf, openScreen } from '../test-support/screen';

const WORK = '11111111-1111-4111-8111-111111111111';
const HOME = '22222222-2222-4222-8222-222222222222';

function identityFor(id: string, overrides: Partial<IdentityProjection> = {}): IdentityProjection {
  return {
    identity_id: id,
    ed25519_pub: 'aa'.repeat(32),
    x25519_pub: 'bb'.repeat(32),
    xwing_pub: 'cc'.repeat(1216),
    fingerprint: 'aa'.repeat(32),
    age_recipient: 'age1classical',
    age1pqc_recipient: 'age1pqc1hybrid',
    archived: false,
    created_at: '2026-01-01T00:00:00Z',
    ...overrides,
  };
}

let names: Record<string, string>;

beforeEach(() => {
  names = { [WORK]: 'Work', [HOME]: 'Home' };
  playCore({
    list_identities: () => [identityFor(WORK), identityFor(HOME, { archived: true })],
    list_identities_labeled: () =>
      Object.entries(names).map(([identity_id, label]) => ({ identity_id, label })),
    identity_record_counts: () => ({ authored: '3', received: '5' }),
    rename_identity: ({ identityId, newLabel }: { identityId: string; newLabel: string }) => {
      names[identityId] = newLabel;
      return identityFor(identityId);
    },
  });
  useLockStore.setState({ ...useLockStore.getInitialState(), unlocked: true, hydrated: true });
});
afterEach(cleanup);

const row = (id: string): Promise<HTMLElement> => screen.findByTestId(`identity-row-${id}`);
const open = async (id: string): Promise<HTMLElement> => {
  fireEvent.click(await row(id));
  return screen.findByTestId('identity-detail');
};
const count = (what: string): string | undefined =>
  screen.queryByTestId(`identity-count-${what}`)?.textContent ?? undefined;

it('while the vault is locked asks for no names, and offers nothing that needs it', async () => {
  useLockStore.setState({ unlocked: false });
  openScreen(<IdentitiesView />);
  const locked = await row(WORK);
  await open(WORK);
  expect(callsOf('list_identities_labeled')).toEqual([]);
  expect(locked.textContent).not.toContain('Work');
  expect(screen.queryByTestId('identity-add')).toBeNull();
  expect(document.querySelector('[data-testid^="action-"]')).toBeNull();
  // The keys can be given to others all the same.
  expect(screen.getByTestId('identity-key-ed25519-hex').textContent).toBe('aa'.repeat(32));
});

it('shows both addresses and the signing key, and what has come of the identity', async () => {
  openScreen(<IdentitiesView />);
  await open(WORK);
  const key = (id: string): string | null => screen.getByTestId(`identity-key-${id}`).textContent;
  expect(key('xwing-recipient')).toBe('age1pqc1hybrid');
  expect(key('x25519-recipient')).toBe('age1classical');
  expect(key('ed25519-hex')).toBe('aa'.repeat(32));
  await waitFor(() => expect(count('authored')).toContain('3'));
  expect(count('received')).toContain('5');
  expect(callsOf('identity_record_counts')).toEqual([{ identityId: WORK }]);
});

it('counts again when there may be more records, and keeps the last numbers meanwhile', async () => {
  openScreen(<IdentitiesView />);
  await open(WORK);
  await waitFor(() => expect(count('received')).toContain('5'));
  answer({ identity_record_counts: () => ({ authored: '3', received: '6' }) });
  act(() => useChangesStore.setState(({ inbox }) => ({ inbox: inbox + 1 })));
  expect(count('received')).toContain('5');
  await waitFor(() => expect(count('received')).toContain('6'));
});

it('shows a new name everywhere as soon as it is given', async () => {
  openScreen(<IdentitiesView />);
  const detail = await open(WORK);
  await within(detail).findByText('Work');
  fireEvent.click(screen.getByTestId('action-rename'));
  const field = await screen.findByTestId<HTMLInputElement>('identity-label-input');
  // One changes the name there is.
  expect(field.value).toBe('Work');
  fireEvent.change(field, { target: { value: 'Office' } });
  fireEvent.submit(field.closest('form')!);
  await within(detail).findByText('Office');
  await within(await row(WORK)).findByText('Office');
  expect(screen.queryByTestId('identity-label-input')).toBeNull();
});

it('offers in the menu of a row what the bar has, for that identity', async () => {
  openScreen(<IdentitiesView />);
  await open(WORK);
  expect(menuOf(await row(HOME))).toEqual(['rename', 'seed', 'archive']);
  // An archived one is taken back.
  fireEvent.click(screen.getByTestId('menu-archive'));
  await waitFor(() =>
    expect(callsOf('archive_identity')).toEqual([{ identityId: HOME, archived: false }]),
  );
});

it('closes what is open for an identity when the vault is locked', async () => {
  openScreen(<IdentitiesView />);
  await open(WORK);
  fireEvent.click(screen.getByTestId('action-rename'));
  await screen.findByTestId('identity-label-input');
  act(() => useLockStore.setState({ unlocked: false, locks: 1 }));
  expect(screen.queryByTestId('identity-label-input')).toBeNull();
  // It is still the one the user looks at.
  await screen.findByTestId('identity-detail');
});

it('begins with the way to a first identity', async () => {
  answer({ list_identities: () => [] });
  openScreen(<IdentitiesView />);
  await screen.findByTestId('identities-list-empty');
  expect(screen.getByTestId('identity-generate')).toBeDefined();
  expect(screen.getByTestId('identity-import')).toBeDefined();
});

it('says that the identities could not be read, and not that there are none', async () => {
  answer({
    list_identities: () => {
      throw { code: 'internal', message: 'x' };
    },
  });
  openScreen(<IdentitiesView />);
  await screen.findByTestId('identities-list-failed');
  expect(screen.queryByTestId('identities-list-empty')).toBeNull();
  answer({ list_identities: () => [identityFor(WORK)] });
  fireEvent.click(screen.getByTestId('identities-list-retry'));
  await row(WORK);
  expect(screen.queryByTestId('identities-list-failed')).toBeNull();
});
