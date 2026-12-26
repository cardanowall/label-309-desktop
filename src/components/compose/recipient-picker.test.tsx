// @vitest-environment jsdom

// Recipient-picker behaviour: the contacts-backed combobox (filter to
// "can receive sealed", one entry with BOTH addresses per selected contact,
// at-input mismatch flag BEFORE any add), the raw-address paste fallback
// (Enter/blur, the pinned use-pasted row, contact resolution by address), the
// self-address fold into keep-a-copy, and the "Save to contacts" upgrade
// through the shared contact dialog (saving is optional — declining never
// blocks the send). Assertions are on store state, command calls, roles and
// data hooks — never on copy strings or CSS tokens.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../../test-support/jsdom-polyfills';
import type { ContactDto_Serialize, IdentityProjection } from '../../bindings';

const invokeMock = vi.fn();
type EventListener = (event: { payload: unknown }) => void;
const listeners = new Map<string, Set<EventListener>>();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, cb: EventListener) => {
    const set = listeners.get(name) ?? new Set<EventListener>();
    set.add(cb);
    listeners.set(name, set);
    return Promise.resolve(() => set.delete(cb));
  },
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { TestIntlProvider } from '../../test-support/intl';
import { RecipientsPicker } from './recipient-picker';
import { useActiveIdentityStore } from '../../stores/active-identity-store';
import { useComposeStore } from '../../stores/compose-store';
import { useContactsStore } from '../../stores/contacts-store';

const OWN_CLASSICAL = 'age1ownclassicaladdress';
const OWN_PQC = 'age1pqc1ownpqcaddress';

const IDENTITY: IdentityProjection = {
  identity_id: '11111111-1111-4111-8111-111111111111',
  ed25519_pub: '3d'.repeat(32),
  x25519_pub: 'aa'.repeat(32),
  xwing_pub: 'bb'.repeat(1216),
  fingerprint: '3d'.repeat(32),
  age_recipient: OWN_CLASSICAL,
  age1pqc_recipient: OWN_PQC,
  archived: false,
  created_at: '2026-01-01T00:00:00Z',
};

const KEY_ALICE = 'aa'.repeat(32);
const KEY_BOB = 'bb'.repeat(32);
const KEY_CARL = 'cc'.repeat(32);
const KEY_DANA = 'dd'.repeat(32);

const ALICE_CLASSICAL = 'age1aliceclassical';
const ALICE_PQC = 'age1pqc1alicepqc';
const BOB_CLASSICAL = 'age1bobclassical';
const DANA_PQC = 'age1pqc1danapqc';

function contactFor(
  ed25519Pub: string,
  label: string,
  overrides: Partial<ContactDto_Serialize> = {},
): ContactDto_Serialize {
  return {
    ed25519_pub: ed25519Pub,
    label,
    fingerprint: ed25519Pub,
    x25519_recipient: null,
    xwing_recipient: null,
    verified_via: null,
    verified_at: null,
    notes: null,
    added_at: '1700000000',
    ...overrides,
  };
}

// Alice can receive under either scheme; Bob is classical-only; Carl cannot
// receive at all; Dana is post-quantum-only.
const ALICE = contactFor(KEY_ALICE, 'Alice', {
  x25519_recipient: ALICE_CLASSICAL,
  xwing_recipient: ALICE_PQC,
});
const BOB = contactFor(KEY_BOB, 'Bob', { x25519_recipient: BOB_CLASSICAL });
const CARL = contactFor(KEY_CARL, 'Carl');
const DANA = contactFor(KEY_DANA, 'Dana', { xwing_recipient: DANA_PQC });

// Route the picker's reads; individual tests override add_contact.
function routeCommands(handlers: Record<string, (args?: unknown) => unknown> = {}): void {
  invokeMock.mockImplementation((cmd: string, args?: unknown) => {
    const handler = handlers[cmd];
    if (handler !== undefined) {
      try {
        return Promise.resolve(handler(args));
      } catch (e) {
        return Promise.reject(e);
      }
    }
    if (cmd === 'list_identities') return Promise.resolve([IDENTITY]);
    if (cmd === 'list_contacts') return Promise.resolve([ALICE, BOB, CARL, DANA]);
    return Promise.resolve(null);
  });
}

function renderPicker(): ReturnType<typeof render> {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <TestIntlProvider>
      <QueryClientProvider client={client}>
        <RecipientsPicker />
      </QueryClientProvider>
    </TestIntlProvider>,
  );
  return view;
}

// Wait for the contacts list read to land so suggestions are deterministic.
async function pickerWithContacts(): Promise<void> {
  renderPicker();
  await waitFor(() => {
    expect(useContactsStore.getState().phase).toBe('ready');
  });
}

function input(): HTMLElement {
  return screen.getByTestId('compose-recipient-input');
}

beforeEach(() => {
  invokeMock.mockReset();
  listeners.clear();
  routeCommands();
  useComposeStore.getState().reset();
  useContactsStore.setState(useContactsStore.getInitialState());
  useActiveIdentityStore.setState({ activeIdentityId: IDENTITY.identity_id });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('RecipientsPicker combobox', () => {
  it('suggests only contacts that can receive sealed proofs, on focus', async () => {
    await pickerWithContacts();

    fireEvent.focus(input());
    expect(screen.getByTestId('compose-recipient-listbox')).not.toBeNull();
    expect(screen.getByTestId(`compose-recipient-option-${KEY_ALICE}`)).not.toBeNull();
    expect(screen.getByTestId(`compose-recipient-option-${KEY_BOB}`)).not.toBeNull();
    expect(screen.queryByTestId(`compose-recipient-option-${KEY_CARL}`)).toBeNull();
  });

  it('filters by label substring', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'ali' } });
    expect(screen.getByTestId(`compose-recipient-option-${KEY_ALICE}`)).not.toBeNull();
    expect(screen.queryByTestId(`compose-recipient-option-${KEY_BOB}`)).toBeNull();
  });

  it('selecting a dual-address contact adds ONE entry with both addresses + metadata and leaves the suggestions', async () => {
    await pickerWithContacts();

    fireEvent.focus(input());
    fireEvent.click(screen.getByTestId(`compose-recipient-option-${KEY_ALICE}`));

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]).toMatchObject({
      classical: ALICE_CLASSICAL,
      pqc: ALICE_PQC,
      label: 'Alice',
      ed25519Pub: KEY_ALICE,
    });

    // The entered row renders the contact form: label + no save affordance.
    expect(screen.getByTestId('compose-recipient-label')).not.toBeNull();
    expect(screen.queryByTestId('compose-recipient-save-contact')).toBeNull();

    // Already-added contacts leave the suggestion list.
    fireEvent.focus(input());
    expect(screen.queryByTestId(`compose-recipient-option-${KEY_ALICE}`)).toBeNull();
    expect(screen.getByTestId(`compose-recipient-option-${KEY_BOB}`)).not.toBeNull();
  });

  it('ArrowDown + Enter selects the active option; Escape closes the popup', async () => {
    await pickerWithContacts();

    fireEvent.focus(input());
    fireEvent.keyDown(input(), { key: 'ArrowDown' });
    expect(input().getAttribute('aria-activedescendant')).toBe(
      `compose-recipient-option-${KEY_ALICE}`,
    );
    fireEvent.keyDown(input(), { key: 'Enter' });
    expect(useComposeStore.getState().recipients[0]?.label).toBe('Alice');

    fireEvent.focus(input());
    expect(screen.getByTestId('compose-recipient-listbox')).not.toBeNull();
    fireEvent.keyDown(input(), { key: 'Escape' });
    expect(screen.queryByTestId('compose-recipient-listbox')).toBeNull();
  });

  it('shows the no-matches row when nothing matches and the text is not an address', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'zzz' } });
    expect(screen.getByTestId('compose-recipient-no-matches')).not.toBeNull();
    expect(screen.queryByTestId('compose-recipient-use-pasted')).toBeNull();
  });
});

describe('RecipientsPicker paste fallback', () => {
  it('a valid pasted address adds an unlabeled entry on Enter', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'age1pqc1freshpaste' } });
    fireEvent.keyDown(input(), { key: 'Enter' });

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]).toMatchObject({ pqc: 'age1pqc1freshpaste', classical: null });
    expect(recipients[0]?.label).toBeUndefined();
    expect((input() as HTMLInputElement).value).toBe('');
    // An unlabeled row offers the save-to-contacts affordance.
    expect(screen.getByTestId('compose-recipient-save-contact')).not.toBeNull();
  });

  it('a valid pasted address commits on blur', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'age1blurpaste' } });
    fireEvent.blur(input());

    expect(useComposeStore.getState().recipients[0]).toMatchObject({
      classical: 'age1blurpaste',
      pqc: null,
    });
  });

  it('does not commit the draft when focus moves to the picker’s own row buttons', async () => {
    await pickerWithContacts();

    // An entered recipient provides a row button to click.
    fireEvent.change(input(), { target: { value: 'age1pqc1heldpaste' } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    expect(useComposeStore.getState().recipients).toHaveLength(1);

    // Unconfirmed text sits in the input; clicking the row's remove button
    // blurs the input with focus landing INSIDE the picker — that must not
    // silently commit the text.
    fireEvent.change(input(), { target: { value: 'age1pqc1unconfirmed' } });
    const remove = screen.getByTestId('compose-recipient-remove');
    fireEvent.blur(input(), { relatedTarget: remove });
    fireEvent.click(remove);

    expect(useComposeStore.getState().recipients).toHaveLength(0);
    expect((input() as HTMLInputElement).value).toBe('age1pqc1unconfirmed');
  });

  it('the pinned use-pasted option commits the paste on click', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'age1pqc1pinnedrow' } });
    fireEvent.click(screen.getByTestId('compose-recipient-use-pasted'));

    expect(useComposeStore.getState().recipients[0]?.pqc).toBe('age1pqc1pinnedrow');
  });

  it('is that address and no other, whoever has it, with the name of the contact beside it', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: ALICE_CLASSICAL.toUpperCase() } });
    fireEvent.keyDown(input(), { key: 'Enter' });

    const [only] = useComposeStore.getState().recipients;
    expect(only).toMatchObject({ classical: ALICE_CLASSICAL, pqc: null });
    expect(only?.ed25519Pub).toBeUndefined();
    expect(screen.getByTestId('compose-recipient-owner').textContent).toBe('Alice');
    expect(screen.queryByTestId('compose-recipient-save-contact')).toBeNull();
  });

  it('offers the contact beside the address, to be chosen with all of theirs', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: ALICE_CLASSICAL } });
    fireEvent.click(screen.getByTestId(`compose-recipient-option-${KEY_ALICE}`));

    expect(useComposeStore.getState().recipients).toMatchObject([
      { classical: ALICE_CLASSICAL, pqc: ALICE_PQC, label: 'Alice', ed25519Pub: KEY_ALICE },
    ]);
  });

  it('is not committed by the Enter that ends the composition of a name', async () => {
    await pickerWithContacts();
    fireEvent.change(input(), { target: { value: ALICE_CLASSICAL } });
    fireEvent.keyDown(input(), { key: 'Enter', isComposing: true });
    expect(useComposeStore.getState().recipients).toEqual([]);
  });
});

describe('two contacts with an address in common', () => {
  const TWIN = contactFor('ee'.repeat(32), 'Twin', { x25519_recipient: BOB_CLASSICAL });
  beforeEach(() => routeCommands({ list_contacts: () => [BOB, TWIN] }));

  it('are two people to choose from', async () => {
    await pickerWithContacts();
    fireEvent.focus(input());
    fireEvent.click(await screen.findByTestId(`compose-recipient-option-${KEY_BOB}`));
    fireEvent.focus(input());
    fireEvent.click(await screen.findByTestId(`compose-recipient-option-${TWIN.ed25519_pub}`));
    const { recipients } = useComposeStore.getState();
    expect(recipients.map((one) => one.label)).toEqual(['Bob', 'Twin']);
  });

  it('are not guessed at when the address is pasted', async () => {
    await pickerWithContacts();
    fireEvent.change(input(), { target: { value: BOB_CLASSICAL } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    const [only] = useComposeStore.getState().recipients;
    expect(only).toMatchObject({ classical: BOB_CLASSICAL });
    expect(only?.ed25519Pub).toBeUndefined();
    expect(screen.queryByTestId('compose-recipient-owner')).toBeNull();
  });
});

describe('an address in capitals', () => {
  it('is that of the user all the same', async () => {
    useComposeStore.getState().setSealToSelf(false);
    await pickerWithContacts();
    fireEvent.change(input(), { target: { value: OWN_PQC.toUpperCase() } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    expect(useComposeStore.getState().recipients).toEqual([]);
    expect(useComposeStore.getState().sealToSelf).toBe(true);
  });
});

describe('RecipientsPicker self-address fold', () => {
  it('pasting the active identity’s address folds into keep-a-copy instead of adding a row', async () => {
    useComposeStore.getState().setSealToSelf(false);
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: OWN_CLASSICAL } });
    fireEvent.keyDown(input(), { key: 'Enter' });

    expect(useComposeStore.getState().recipients).toHaveLength(0);
    expect(useComposeStore.getState().sealToSelf).toBe(true);
    expect(screen.getByTestId('compose-recipient-self-folded')).not.toBeNull();
    expect((input() as HTMLInputElement).value).toBe('');
  });

  it('the post-quantum own address folds too, and the note clears on the next keystroke', async () => {
    useComposeStore.getState().setSealToSelf(false);
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: OWN_PQC } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    expect(useComposeStore.getState().sealToSelf).toBe(true);
    expect(screen.getByTestId('compose-recipient-self-folded')).not.toBeNull();

    fireEvent.change(input(), { target: { value: 'a' } });
    expect(screen.queryByTestId('compose-recipient-self-folded')).toBeNull();
  });
});

describe('RecipientsPicker save-to-contacts', () => {
  it('opens the shared dialog with the pasted address prefilled + the composer intro; saving upgrades the row', async () => {
    const savedContact = contactFor(KEY_BOB, 'Bobby', {
      x25519_recipient: BOB_CLASSICAL,
      xwing_recipient: 'age1pqc1savedpaste',
    });
    routeCommands({
      add_contact: () => ({ kind: 'saved', contact: savedContact }),
    });
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'age1pqc1savedpaste' } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    fireEvent.click(screen.getByTestId('compose-recipient-save-contact'));

    // The shared form, with the composer-specific intro and the pasted address
    // prefilled into the post-quantum field.
    expect(screen.getByTestId('contact-form')).not.toBeNull();
    expect(screen.getByTestId('contact-form-intro')).not.toBeNull();
    expect((screen.getByTestId('contact-pqc-input') as HTMLInputElement).value).toBe(
      'age1pqc1savedpaste',
    );

    fireEvent.change(screen.getByTestId('contact-label-input'), { target: { value: 'Bobby' } });
    fireEvent.change(screen.getByTestId('contact-signing-key-input'), {
      target: { value: KEY_BOB },
    });
    fireEvent.submit(screen.getByTestId('contact-form'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        'add_contact',
        expect.objectContaining({
          input: expect.objectContaining({
            ed25519_pub: KEY_BOB,
            label: 'Bobby',
            xwing_recipient: 'age1pqc1savedpaste',
          }),
        }),
      );
    });

    // The row upgraded to the saved contact: label + merged addresses.
    await waitFor(() => {
      expect(useComposeStore.getState().recipients[0]).toMatchObject({
        pqc: 'age1pqc1savedpaste',
        classical: BOB_CLASSICAL,
        label: 'Bobby',
        ed25519Pub: KEY_BOB,
      });
    });
    await waitFor(() => {
      expect(screen.queryByTestId('contact-form')).toBeNull();
    });
    expect(screen.queryByTestId('compose-recipient-save-contact')).toBeNull();
  });

  it('declining the save keeps the recipient exactly as entered', async () => {
    await pickerWithContacts();

    fireEvent.change(input(), { target: { value: 'age1pqc1keptpaste' } });
    fireEvent.keyDown(input(), { key: 'Enter' });
    fireEvent.click(screen.getByTestId('compose-recipient-save-contact'));
    expect(screen.getByTestId('contact-form')).not.toBeNull();

    fireEvent.click(screen.getByTestId('contact-cancel'));

    await waitFor(() => {
      expect(screen.queryByTestId('contact-form')).toBeNull();
    });
    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]).toMatchObject({ pqc: 'age1pqc1keptpaste' });
    expect(recipients[0]?.label).toBeUndefined();
    expect(invokeMock).not.toHaveBeenCalledWith('add_contact', expect.anything());
    // The affordance survives — saving stays available, never required.
    expect(screen.getByTestId('compose-recipient-save-contact')).not.toBeNull();
  });
});
