// @vitest-environment jsdom

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import type {
  ContactAnswer_Serialize,
  ContactDto_Serialize,
  ContactInput_Deserialize,
} from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { ContactsView } from './contacts-view';
import { useComposeStore } from '../stores/compose-store';
import { useContactDraftsStore } from '../stores/contact-drafts-store';
import { useContactsStore } from '../stores/contacts-store';
import { useRouteStore } from '../stores/route-store';
import { resetComposer } from '../test-support/composer';
import { answer, callsOf, deferred } from '../test-support/core';
import { chooseMore, menuOf, openScreen, rowIds, typeInto } from '../test-support/screen';

const ALICE = 'aa'.repeat(32);
const BOB = 'bb'.repeat(32);

function contactFor(
  ed25519_pub: string,
  overrides: Partial<ContactDto_Serialize> = {},
): ContactDto_Serialize {
  return {
    ed25519_pub,
    label: 'Alice',
    fingerprint: ed25519_pub,
    x25519_recipient: 'age1alice',
    xwing_recipient: null,
    verified_via: null,
    verified_at: null,
    notes: null,
    added_at: '1700000000',
    ...overrides,
  };
}

let contacts: ContactDto_Serialize[];

const saved = (input: ContactInput_Deserialize): ContactAnswer_Serialize => {
  const contact = contactFor(input.ed25519_pub, input as Partial<ContactDto_Serialize>);
  contacts = [...contacts.filter((one) => one.ed25519_pub !== input.ed25519_pub), contact];
  return { kind: 'saved', contact };
};

beforeEach(() => {
  resetComposer();
  contacts = [
    contactFor(ALICE, {
      notes: 'Notary in Turin',
      verified_via: 'in_person',
      verified_at: '1700000001',
    }),
    contactFor(BOB, { label: 'Bob', x25519_recipient: null }),
  ];
  answer({
    list_contacts: () => contacts,
    add_contact: ({ input }: { input: ContactInput_Deserialize }) => {
      const contact = contacts.find((one) => one.ed25519_pub === input.ed25519_pub);
      return contact === undefined ? saved(input) : { kind: 'exists', contact };
    },
    change_contact: ({ input }: { input: ContactInput_Deserialize }) => saved(input),
    delete_contact: ({ ed25519Pub }: { ed25519Pub: string }) => {
      contacts = contacts.filter((one) => one.ed25519_pub !== ed25519Pub);
      return true;
    },
  });
  useContactsStore.setState(useContactsStore.getInitialState());
  useContactDraftsStore.setState(useContactDraftsStore.getInitialState());
  useRouteStore.setState({ route: 'contacts' });
});
afterEach(cleanup);

const open = async (key: string): Promise<HTMLElement> => {
  fireEvent.click(await screen.findByTestId(`contact-row-${key}`));
  return screen.findByTestId('contact-detail');
};
const valueOf = (testId: string): string => screen.getByTestId<HTMLInputElement>(testId).value;
const submit = (): void => void fireEvent.submit(screen.getByTestId('contact-form'));

it('shows the whole key of a contact, to compare it with what they say it is', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  expect(screen.getByTestId('contact-fingerprint-value').textContent).toBe(ALICE);
});

it('offers to write only to who has an address to seal to', async () => {
  openScreen(<ContactsView />);
  await open(BOB);
  expect(screen.queryByTestId('action-write')).toBeNull();
  expect(menuOf(screen.getByTestId(`contact-row-${BOB}`))).toEqual(['edit', 'delete']);
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });

  await open(ALICE);
  fireEvent.click(screen.getByTestId('action-write'));
  expect(useComposeStore.getState().recipients).toMatchObject([{ ed25519Pub: ALICE }]);
  expect(useRouteStore.getState().route).toBe('compose');
});

it('finds a contact by name, by what was noted of them, and by any of their keys', async () => {
  openScreen(<ContactsView />);
  await screen.findByTestId(`contact-row-${BOB}`);
  for (const [typed, found] of [
    [' ALI', [ALICE]],
    ['turin', [ALICE]],
    ['age1al', [ALICE]],
    [BOB.slice(0, 12), [BOB]],
    ['nobody', []],
  ] as const) {
    typeInto('contacts-search', typed);
    expect(rowIds()).toEqual(found.map((key) => `contact-row-${key}`));
  }
  expect(screen.getByTestId('contacts-list-empty')).toBeDefined();
});

it('writes down a new contact, with nothing in the fields that were left empty, and opens it', async () => {
  const carol = 'cc'.repeat(32);
  openScreen(<ContactsView />);
  fireEvent.click(await screen.findByTestId('contacts-add'));
  typeInto('contact-label-input', 'Carol');
  typeInto('contact-signing-key-input', carol);
  submit();
  await screen.findByTestId('contact-detail');
  expect(callsOf('add_contact')).toEqual([
    {
      input: {
        ed25519_pub: carol,
        label: 'Carol',
        x25519_recipient: null,
        xwing_recipient: null,
        verified_via: null,
        notes: null,
      },
    },
  ]);
  expect(screen.getByTestId(`contact-row-${carol}`).getAttribute('aria-selected')).toBe('true');
});

it('says at the field what the core does not take of it, and apart from them what went wrong', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('edit');
  typeInto('contact-label-input', 'Alicia');
  for (const [field, testId] of [
    ['signing_key', 'contact-signing-key'],
    ['classical_address', 'contact-classical'],
    ['pq_address', 'contact-pqc'],
  ] as const) {
    answer({ change_contact: () => ({ kind: 'invalid', field }) });
    submit();
    await screen.findByTestId(`${testId}-error`);
    expect(screen.getAllByRole('alert')).toHaveLength(1);
  }
  // It holds for what was in the field, and not for what is typed after it.
  typeInto('contact-pqc-input', 'age1pqc1other');
  expect(screen.queryByRole('alert')).toBeNull();

  answer({
    change_contact: () => {
      throw { code: 'internal', message: 'x' };
    },
  });
  submit();
  const problem = await screen.findByTestId('contact-submit-error');
  expect(problem.dataset.obstacle).toBe('failed');
  expect(screen.getAllByRole('alert')).toHaveLength(1);
  expect(valueOf('contact-label-input')).toBe('Alicia');
});

it('changes nothing of a contact whose key is typed for a new one, and leads to it', async () => {
  openScreen(<ContactsView />);
  fireEvent.click(await screen.findByTestId('contacts-add'));
  typeInto('contact-label-input', 'Somebody');
  typeInto('contact-signing-key-input', BOB);
  typeInto('contact-classical-input', 'age1bob');
  submit();
  fireEvent.click(await screen.findByTestId('contact-edit-existing'));
  expect(callsOf('change_contact')).toEqual([]);
  // The form is that of the contact, with the address that was typed.
  expect(screen.getByTestId(`contact-row-${BOB}`).getAttribute('aria-selected')).toBe('true');
  expect(valueOf('contact-label-input')).toBe('Bob');
  expect(valueOf('contact-classical-input')).toBe('age1bob');
  submit();
  await screen.findByTestId('contact-detail');
  expect(callsOf('change_contact')).toMatchObject([
    { input: { ed25519_pub: BOB, label: 'Bob', x25519_recipient: 'age1bob' } },
  ]);
});

it('takes a check for one of the address it was made of, until the user says otherwise', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('edit');
  typeInto('contact-notes-input', 'Notary in Rome');
  submit();
  await screen.findByTestId('contact-detail');
  expect(callsOf('change_contact').at(-1)).toMatchObject({ input: { verified_via: 'in_person' } });

  chooseMore('edit');
  typeInto('contact-classical-input', 'age1other');
  expect(screen.getByTestId('contact-check-again')).toBeDefined();
  typeInto('contact-classical-input', 'age1alice');
  expect(screen.queryByTestId('contact-check-again')).toBeNull();
  typeInto('contact-classical-input', 'age1other');
  submit();
  await screen.findByTestId('contact-detail');
  expect(callsOf('change_contact').at(-1)).toMatchObject({
    input: { x25519_recipient: 'age1other', verified_via: null },
  });
});

it('takes a check the user has just chosen for one of what was in the form then', async () => {
  const at = (key: string): void =>
    void fireEvent.keyDown(document.activeElement ?? document.body, { key });
  openScreen(<ContactsView />);
  await open(BOB);
  chooseMore('edit');
  typeInto('contact-classical-input', 'age1bob');
  screen.getByTestId('contact-verified-via').focus();
  at('Enter');
  const inPerson = await screen.findByRole('option', { name: 'In person' });
  fireEvent.keyDown(inPerson, { key: 'Enter' });
  expect(screen.queryByTestId('contact-check-again')).toBeNull();
  typeInto('contact-classical-input', 'age1mallory');
  expect(screen.getByTestId('contact-check-again')).toBeDefined();
  // Without it, what was checked is all that is left.
  typeInto('contact-classical-input', '');
  expect(screen.queryByTestId('contact-check-again')).toBeNull();
  typeInto('contact-classical-input', 'age1mallory');
  submit();
  await screen.findByTestId('contact-detail');
  expect(callsOf('change_contact').at(-1)).toMatchObject({
    input: { x25519_recipient: 'age1mallory', verified_via: null },
  });
});

it('takes nothing more while it is kept, for that would be lost', async () => {
  const keeping = deferred<unknown>();
  answer({ change_contact: () => keeping.promise });
  openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('edit');
  typeInto('contact-notes-input', 'Notary in Rome');
  submit();
  typeInto('contact-notes-input', 'Notary in Rome, moved');
  expect(valueOf('contact-notes-input')).toBe('Notary in Rome');
  await act(async () => keeping.reject({ code: 'db-error', message: 'x' }));
  typeInto('contact-notes-input', 'Notary in Rome, moved');
  expect(valueOf('contact-notes-input')).toBe('Notary in Rome, moved');
});

it('keeps what was typed when the user looks at another contact or leaves the screen', async () => {
  const { unmount } = openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('edit');
  typeInto('contact-label-input', 'Alicia');
  await open(BOB);
  expect(screen.queryByTestId('contact-form')).toBeNull();
  unmount();

  openScreen(<ContactsView />);
  fireEvent.click(await screen.findByTestId(`contact-row-${ALICE}`));
  expect(valueOf('contact-label-input')).toBe('Alicia');
  fireEvent.click(screen.getByTestId('contact-cancel'));
  expect(screen.getByTestId('contact-detail').textContent).toContain('Alice');
  expect(callsOf('change_contact')).toEqual([]);
});

it('gives a deleted contact back as it was', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('delete');
  await waitFor(() => expect(rowIds()).toEqual([`contact-row-${BOB}`]));
  expect(screen.queryByTestId('contact-detail')).toBeNull();

  const toast = await screen.findByTestId('toast');
  fireEvent.click(toast.querySelector('button')!);
  await waitFor(() => expect(rowIds()).toContain(`contact-row-${ALICE}`));
  expect(contacts.find((one) => one.ed25519_pub === ALICE)).toMatchObject({
    label: 'Alice',
    x25519_recipient: 'age1alice',
    notes: 'Notary in Turin',
    verified_via: 'in_person',
    verified_at: '1700000001',
  });
});

it('shows a change as soon as it is kept, and not only when all contacts are read again', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  const reading = deferred<unknown>();
  answer({ list_contacts: () => reading.promise });
  chooseMore('edit');
  typeInto('contact-label-input', 'Zoe');
  submit();
  await waitFor(() =>
    expect(screen.getByTestId(`contact-row-${ALICE}`).textContent).toContain('Zoe'),
  );
  // The list goes by the names.
  expect(rowIds()).toEqual([`contact-row-${BOB}`, `contact-row-${ALICE}`]);
  reading.resolve(contacts);
});

it('does not come back to a contact whose form was left before it was kept', async () => {
  const keeping = deferred<unknown>();
  answer({ change_contact: () => keeping.promise });
  openScreen(<ContactsView />);
  await open(ALICE);
  chooseMore('edit');
  submit();
  await open(BOB);
  keeping.resolve({ kind: 'saved', contact: contacts[0] });
  await new Promise((resolve) => setTimeout(resolve));
  expect(screen.getByTestId(`contact-row-${BOB}`).getAttribute('aria-selected')).toBe('true');
});

it('shows no contact that the search does not find, and always the one that was just kept', async () => {
  openScreen(<ContactsView />);
  await open(ALICE);
  typeInto('contacts-search', 'bob');
  expect(screen.queryByTestId('contact-detail')).toBeNull();
  await open(BOB);
  chooseMore('edit');
  typeInto('contact-label-input', 'Robert');
  typeInto('contact-notes-input', '');
  submit();
  await waitFor(() => expect(screen.queryByTestId('contact-form')).toBeNull());
  await waitFor(() => expect(rowIds()).toContain(`contact-row-${BOB}`));
  expect(screen.getByTestId('contact-detail').textContent).toContain('Robert');
});
