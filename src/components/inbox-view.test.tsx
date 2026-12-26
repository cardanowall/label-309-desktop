// @vitest-environment jsdom

// A core with messages in it, as the window sees it: what is put away, read or blocked is
// so for the next reading, and the window is told of it.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { useEffect, type ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type {
  ContactDto_Serialize,
  InboxItemDto_Serialize,
  InboxScanStatusDto,
  RecordDetailFullDto_Serialize,
  TrustBadge,
  RecordKey,
} from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { InboxView } from './inbox-view';
import { useComposeStore } from '../stores/compose-store';
import { useContactsStore } from '../stores/contacts-store';
import { useExplorerStore } from '../stores/explorer-store';
import { useInboxStore } from '../stores/inbox-store';
import { useLockStore } from '../stores/lock-store';
import { useRouteStore } from '../stores/route-store';
import { useVerifyStore } from '../stores/verify-store';
import { answer, callsOf, playCore, say } from '../test-support/core';
import { recordDetail } from '../test-support/record-detail';
import { menuOf, openMore, openScreen, rowIds, typeInto } from '../test-support/screen';

const ALICE = 'ab'.repeat(32);
const STRANGER = 'cd'.repeat(32);
const UNKNOWN: TrustBadge = { kind: 'unverified' };

function contactFor(overrides: Partial<ContactDto_Serialize> = {}): ContactDto_Serialize {
  return {
    ed25519_pub: ALICE,
    label: 'Alice',
    fingerprint: ALICE,
    x25519_recipient: 'age1alice',
    xwing_recipient: 'age1pqc1alice',
    verified_via: null,
    verified_at: null,
    notes: null,
    added_at: '1700000000',
    ...overrides,
  };
}

function itemFor(
  txHash: string,
  overrides: Partial<InboxItemDto_Serialize> = {},
): InboxItemDto_Serialize {
  return {
    mirror_seq: '1000',
    tx_hash: txHash,
    sha256: 'cc'.repeat(32),
    network: 'mainnet',
    item_count: 1,
    slot_count: 1,
    is_pq: false,
    recipients: [{ identity_id: 'id-1', item_idx: 0, slot_idx: '0' }],
    read: false,
    dismissed: false,
    block_height: '100',
    block_time: '1700000000',
    num_confirmations: '6',
    signer_ed25519: ALICE,
    trust: { kind: 'contact', label: 'Alice', is_checked: true },
    ...overrides,
  };
}

const fromStranger = (tx: string, overrides: Partial<InboxItemDto_Serialize> = {}) =>
  itemFor(tx, { signer_ed25519: STRANGER, trust: UNKNOWN, ...overrides });

// A record with one sealed file.
function fullFor(txHash: string): RecordDetailFullDto_Serialize {
  return {
    record: {
      v: '1',
      tx_hash: txHash,
      sha256: 'cc'.repeat(32),
      block_height: '100',
      block_time: '1700000000',
      num_confirmations: '6',
      supersedes_tx: null,
      crit: [],
      merkle: [],
    },
    signatures: [
      {
        signer_ed25519: ALICE,
        signer_type: 'in-signature-kid',
        alg: 'EdDSA',
        verdict: 'valid',
      },
    ],
    items: [
      {
        item_idx: 0,
        hashes: [{ alg: 'sha2-256', digest_hex: 'cd'.repeat(32) }],
        uris: ['ar://example'],
        envelope: {
          scheme: '1',
          aead: 'chacha20poly1305',
          kem: 'x25519',
          nonce_hex: 'ef'.repeat(12),
          slot_count: '1',
          has_passphrase: false,
          opaque: false,
        },
      },
    ],
  };
}

const refused = (code: string) => (): never => {
  throw { code, message: 'x' };
};

let messages: Map<string, InboxItemDto_Serialize>;
let blocked: Set<string>;

const has = (...items: InboxItemDto_Serialize[]): void => {
  messages = new Map(items.map((item) => [item.tx_hash, item]));
};
const change = (txHash: string, changes: Partial<InboxItemDto_Serialize>): null => {
  messages.set(txHash, { ...messages.get(txHash)!, ...changes });
  say('inbox-changed', {});
  return null;
};
const scanning = (overrides: Partial<InboxScanStatusDto> = {}): InboxScanStatusDto => ({
  scanning: false,
  identities: [],
  ...overrides,
});

interface Filter {
  readonly scope: string;
  readonly unread_only: boolean;
  readonly open: string | null;
  readonly identity_id: string | null;
  readonly search: string;
}

beforeEach(() => {
  has();
  blocked = new Set();
  playCore({
    inbox_status: () => scanning(),
    list_identities: () => [],
    list_identities_labeled: () => [],
    list_contacts: () => [],
    record_detail: ({ txHash }: { txHash: string }) => recordDetail(fullFor(txHash)),
    inbox_unread_count: () => [...messages.values()].filter((one) => !one.read).length,
    list_inbox: ({ filter }: { filter: Filter }) => ({
      rows: [...messages.values()].filter(
        (one) =>
          one.dismissed === (filter.scope === 'dismissed') &&
          (!filter.unread_only || !one.read || one.tx_hash === filter.open) &&
          !blocked.has(one.signer_ed25519 ?? '') &&
          one.tx_hash.startsWith(filter.search),
      ),
      has_more: false,
    }),
    set_inbox_read: ({ message, read }: { message: RecordKey; read: boolean }) =>
      change(message.tx_hash, { read }),
    set_inbox_dismissed: ({ message, dismissed }: { message: RecordKey; dismissed: boolean }) =>
      change(message.tx_hash, { dismissed }),
    set_sender_blocked: ({ ed25519Pub, blocked: on }: { ed25519Pub: string; blocked: boolean }) => {
      if (on) blocked.add(ed25519Pub);
      else blocked.delete(ed25519Pub);
      say('inbox-changed', {});
      return null;
    },
    list_blocked_senders: () =>
      [...blocked].map((key) => ({
        ed25519_pub: key,
        blocked_at: '1700000000',
        contact_label: null,
        hidden_count: 1,
      })),
  });
  useInboxStore.setState(useInboxStore.getInitialState());
  useContactsStore.setState({ contacts: [] });
  useExplorerStore.setState(useExplorerStore.getInitialState());
  useLockStore.setState(useLockStore.getInitialState());
  useRouteStore.setState({ route: 'inbox' });
  useComposeStore.setState({ publishInFlight: false });
  useComposeStore.getState().reset();
});
afterEach(cleanup);

// As in the window, which follows the messages from its start.
function Followed(): ReactElement {
  useEffect(() => useInboxStore.getState().follow(), []);
  return <InboxView />;
}
const show = (): void => void openScreen(<Followed />);

const open = async (tx: string): Promise<HTMLElement> => {
  fireEvent.click(await screen.findByTestId(`inbox-row-${tx}`));
  return screen.findByTestId('inbox-detail');
};
const choose = (scope: string): void => {
  fireEvent.keyDown(screen.getByTestId('inbox-filter'), { key: 'Enter' });
  fireEvent.click(screen.getByTestId(`inbox-scope-${scope}`));
};
const toast = (): Promise<HTMLElement> => screen.findByTestId('toast');

describe('a row', () => {
  it('says who sent it: a contact by name, a stranger by key, and nobody without a signature', async () => {
    has(
      itemFor('tx-contact'),
      fromStranger('tx-stranger'),
      itemFor('tx-self', { trust: { kind: 'self' } }),
      itemFor('tx-nobody', { signer_ed25519: null, trust: UNKNOWN }),
    );
    show();
    const row = (tx: string): HTMLElement => screen.getByTestId(`inbox-row-${tx}`);
    await screen.findByTestId('inbox-row-tx-contact');
    expect(within(row('tx-contact')).getByText('Alice')).toBeDefined();
    expect(row('tx-stranger').textContent).toContain(STRANGER.slice(0, 10));
    expect(row('tx-self').dataset['sender']).toBe('self');
    // There is no picture of a key where there is no key.
    expect(row('tx-nobody').querySelector('[data-fingerprint]')).toBeNull();
    expect(row('tx-stranger').querySelector('[data-fingerprint]')).not.toBeNull();
  });

  it('is one for a record, however many of its files are for the user', async () => {
    const recipients = [
      { identity_id: 'work', item_idx: 0, slot_idx: '0' },
      { identity_id: 'home', item_idx: 1, slot_idx: '0' },
      { identity_id: 'work', item_idx: 2, slot_idx: '1' },
    ];
    has(itemFor('tx-a', { item_count: 3, recipients }));
    answer({
      list_identities: () => [
        { identity_id: 'work', ed25519_pub: '11'.repeat(32) },
        { identity_id: 'home', ed25519_pub: '22'.repeat(32) },
      ],
      list_identities_labeled: () => [
        { identity_id: 'work', label: 'Office' },
        { identity_id: 'home', label: 'Private' },
      ],
    });
    useLockStore.setState({ unlocked: true });
    show();
    const detail = await open('tx-a');
    expect(rowIds()).toEqual(['inbox-row-tx-a']);
    await waitFor(() =>
      expect(screen.getByTestId('inbox-row-tx-a').textContent).toContain('Office, Private'),
    );
    const listed = within(detail).getByTestId('inbox-sealed-for');
    expect(within(listed).getAllByRole('listitem')).toHaveLength(2);
  });
});

describe('a message', () => {
  it('is read by being opened, and unread again by the action for it', async () => {
    has(itemFor('tx-a'));
    show();
    await open('tx-a');
    const row = screen.getByTestId('inbox-row-tx-a');
    await waitFor(() => expect(row.dataset['read']).toBe('true'));
    fireEvent.click(screen.getByTestId('action-read'));
    await waitFor(() => expect(row.dataset['read']).toBe('false'));
  });

  it('shows its file, which can be opened only while the vault is open', async () => {
    has(itemFor('tx-a'));
    show();
    const detail = await open('tx-a');
    await within(detail).findByTestId('record-item-0');
    const opener = () => within(detail).queryByTestId<HTMLButtonElement>('file-open');
    expect(opener()?.disabled ?? true).toBe(true);
    act(() => useLockStore.setState({ unlocked: true, hydrated: true }));
    await waitFor(() => expect(opener()?.disabled).toBe(false));
  });

  it('gives its place to the next one when it is put away by a key, and comes back when asked', async () => {
    has(itemFor('tx-a'), itemFor('tx-b'), itemFor('tx-c'));
    show();
    await open('tx-a');
    screen.getByTestId('inbox-row-tx-a').focus();
    fireEvent.keyDown(document.activeElement!, { key: 'Delete' });
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-b', 'inbox-row-tx-c']));
    const next = screen.getByTestId('inbox-row-tx-b');
    expect(next.getAttribute('aria-selected')).toBe('true');
    await waitFor(() => expect(document.activeElement).toBe(next));
    await waitFor(() => expect(next.dataset['read']).toBe('true'));

    // The last one has none after it, so the one before is next.
    fireEvent.keyDown(next, { key: 'End' });
    fireEvent.keyDown(screen.getByTestId('inbox-row-tx-c'), { key: 'Delete' });
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-b']));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('inbox-row-tx-b')));

    fireEvent.click(within(screen.getAllByTestId('toast').at(-1)!).getByText('Undo'));
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-b', 'inbox-row-tx-c']));
  });

  it('stays where it is when it could not be put away, and the user is told', async () => {
    has(itemFor('tx-a'), itemFor('tx-b'));
    answer({ set_inbox_dismissed: refused('db-error') });
    show();
    await open('tx-a');
    fireEvent.click(screen.getByTestId('action-dismiss'));
    expect((await toast()).dataset['tone']).toBe('problem');
    expect(rowIds()).toEqual(['inbox-row-tx-a', 'inbox-row-tx-b']);
    expect(screen.getByTestId('inbox-row-tx-a').getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('inbox-row-tx-b').dataset['read']).toBe('false');
  });

  it('offers the same in the bar and in the menu of its row', async () => {
    has(fromStranger('tx-a'));
    show();
    await open('tx-a');
    openMore();
    const inBar = [...document.querySelectorAll('[data-testid^="action-"]')].map((one) =>
      one.getAttribute('data-testid')!.replace('action-', ''),
    );
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(menuOf(screen.getByTestId('inbox-row-tx-a')).sort()).toEqual(inBar.sort());
  });

  it('is shown among all the records', async () => {
    has(itemFor('tx-a'));
    show();
    await open('tx-a');
    openMore();
    fireEvent.click(screen.getByTestId('action-explorer'));
    expect(useExplorerStore.getState().search).toBe('tx-a');
    expect(useRouteStore.getState().route).toBe('explorer');
  });
});

describe('the answer to a message', () => {
  const mainAction = async (tx: string): Promise<string | undefined> => {
    await open(tx);
    return document
      .querySelector<HTMLElement>('[data-testid^="action-"]')
      ?.dataset['testid']?.replace('action-', '');
  };

  it('is sealed to the sender, with the stronger of their addresses', async () => {
    has(itemFor('tx-a'));
    answer({ list_contacts: () => [contactFor()] });
    show();
    await open('tx-a');
    fireEvent.click(await screen.findByTestId('action-reply'));
    const { sealMode, recipients, schemePreference } = useComposeStore.getState();
    expect(sealMode).toBe('people');
    expect(recipients).toMatchObject([
      { ed25519Pub: ALICE, classical: 'age1alice', pqc: 'age1pqc1alice' },
    ]);
    expect(schemePreference).toBe('mlkem768x25519');
    expect(useRouteStore.getState().route).toBe('compose');
  });

  it('does not touch what is being published', async () => {
    has(itemFor('tx-a'));
    answer({ list_contacts: () => [contactFor()] });
    show();
    await open('tx-a');
    useComposeStore.setState({ publishInFlight: true, sealMode: 'passphrase' });
    fireEvent.click(await screen.findByTestId('action-reply'));
    expect(useComposeStore.getState()).toMatchObject({ sealMode: 'passphrase', recipients: [] });
    expect(useRouteStore.getState().route).toBe('compose');
  });

  it('begins with what is missing for it, and is not offered where there is no one to answer', async () => {
    const bob = '11'.repeat(32);
    has(
      itemFor('tx-nobody', { signer_ed25519: null, trust: UNKNOWN }),
      itemFor('tx-self', { trust: { kind: 'self' } }),
      fromStranger('tx-stranger'),
      itemFor('tx-bob', {
        signer_ed25519: bob,
        trust: { kind: 'contact', label: 'Bob', is_checked: false },
      }),
    );
    answer({
      list_contacts: () => [
        contactFor({ ed25519_pub: bob, x25519_recipient: null, xwing_recipient: null }),
      ],
    });
    show();
    expect(await mainAction('tx-nobody')).toBe('read');
    expect(await mainAction('tx-self')).toBe('read');
    expect(await mainAction('tx-bob')).toBe('add-address');
    expect(await mainAction('tx-stranger')).toBe('add-contact');
    fireEvent.click(screen.getByTestId('action-add-contact'));
    const key = await screen.findByTestId<HTMLInputElement>('contact-signing-key-input');
    expect(key.value).toBe(STRANGER);
  });
});

describe('what is listed', () => {
  it('says of the name of a contact whether the user made sure that the key is theirs', async () => {
    has(
      itemFor('tx-checked'),
      itemFor('tx-named', { trust: { kind: 'contact', label: 'Alice', is_checked: false } }),
      fromStranger('tx-stranger'),
    );
    show();
    const markOf = (place: HTMLElement): string | undefined =>
      within(place).queryByTestId('contact-mark')?.dataset['checked'];
    for (const [tx, checked] of [
      ['tx-checked', 'true'],
      ['tx-named', 'false'],
      ['tx-stranger', undefined],
    ] as const) {
      const row = await screen.findByTestId(`inbox-row-${tx}`);
      expect(markOf(row)).toBe(checked);
      fireEvent.click(row);
      expect(markOf(await screen.findByTestId('inbox-detail'))).toBe(checked);
    }
  });

  it('has none of the messages of a blocked sender until they are shown again', async () => {
    has(fromStranger('tx-a'), fromStranger('tx-b', { dismissed: true }), itemFor('tx-c'));
    show();
    await open('tx-a');
    openMore();
    fireEvent.click(screen.getByTestId('action-block'));
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-c']));
    choose('dismissed');
    await screen.findByTestId('inbox-list-empty');

    choose('blocked');
    fireEvent.click(await screen.findByTestId(`inbox-unblock-${STRANGER}`));
    await screen.findByTestId('inbox-blocked-empty');
    // The line over the list says that it is not everything, and is the way back.
    fireEvent.click(screen.getByTestId('inbox-filtered-reset'));
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-a', 'inbox-row-tx-c']));
    expect(screen.queryByTestId('inbox-filtered')).toBeNull();
  });

  it('says that it is for one identity, also when this vault does not have it', async () => {
    has(itemFor('tx-a'));
    show();
    await screen.findByTestId('inbox-row-tx-a');
    act(() => void useInboxStore.getState().setActiveIdentity('of-another-vault'));
    await screen.findByTestId('inbox-filtered');
    fireEvent.click(screen.getByTestId('inbox-filtered-reset'));
    await waitFor(() => expect(useInboxStore.getState().activeIdentityId).toBeNull());
    expect(screen.queryByTestId('inbox-filtered')).toBeNull();
  });

  it('is only the unread ones when that is chosen, and an opened one stays until the next', async () => {
    has(itemFor('tx-a'), itemFor('tx-b', { read: true }), itemFor('tx-c'));
    show();
    await screen.findByTestId('inbox-row-tx-b');
    choose('unread');
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-a', 'inbox-row-tx-c']));
    await open('tx-a');
    await waitFor(() => expect(screen.getByTestId('inbox-row-tx-a').dataset['read']).toBe('true'));
    await open('tx-c');
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-tx-c']));
  });

  it('is searched by the core', async () => {
    has(itemFor('aa11'), itemFor('bb22'));
    show();
    await screen.findByTestId('inbox-row-aa11');
    typeInto('inbox-search', 'bb');
    await waitFor(() => expect(rowIds()).toEqual(['inbox-row-bb22']));
    typeInto('inbox-search', 'zz');
    await screen.findByTestId('inbox-list-empty');
  });

  it('is nothing yet, or could not be read, and these are not the same', async () => {
    let isBroken = true;
    answer({
      list_inbox: () => {
        if (isBroken) throw { code: 'db-error', message: '' };
        return { rows: [], has_more: false };
      },
    });
    show();
    const retry = await screen.findByTestId('inbox-list-retry');
    expect(screen.queryByTestId('inbox-list-empty')).toBeNull();
    isBroken = false;
    fireEvent.click(retry);
    await screen.findByTestId('inbox-list-empty');
    expect(screen.queryByTestId('inbox-list-retry')).toBeNull();
  });

  it('shows nothing of another record that is in its transaction by now', async () => {
    has(itemFor('tx-a', { read: true, sha256: 'ab'.repeat(32) }));
    show();
    const detail = await open('tx-a');
    await waitFor(() => expect(callsOf('record_detail')).not.toEqual([]));
    await new Promise((resolve) => setTimeout(resolve));
    expect(within(detail).queryByTestId('record-item-0')).toBeNull();
    // Once the list was read again, it is that one.
    messages.set('tx-a', itemFor('tx-a', { read: true }));
    act(() => say('inbox-changed', {}));
    await within(detail).findByTestId('record-item-0');
  });

  it('is verified on the network it is on, whichever gateway is active', async () => {
    has(itemFor('tx-a', { read: true, network: 'preprod' }));
    show();
    await open('tx-a');
    openMore();
    fireEvent.click(screen.getByTestId('action-verify'));
    expect(useVerifyStore.getState().network).toBe('preprod');
  });

  it('keeps a message whose record could not be read, and says so', async () => {
    has(itemFor('tx-a', { read: true }));
    answer({ record_detail: refused('db-error') });
    show();
    await open('tx-a');
    expect((await screen.findByTestId('inbox-detail-error')).getAttribute('role')).toBe('alert');
  });
});

describe('the search in the background', () => {
  it('says how far the first one is, by the identity that is the furthest behind', async () => {
    const one = (id: string, scanned: string, backfilled = false) => ({
      identity_id: id,
      scanned_seq: scanned,
      target_seq: '200',
      backfilled,
    });
    answer({
      inbox_status: () =>
        scanning({
          scanning: true,
          identities: [one('a', '150'), one('b', '50'), one('c', '0', true)],
        }),
    });
    show();
    const progress = await screen.findByTestId('inbox-backfill');
    expect(progress.dataset['backfillPercent']).toBe('25');
    expect(screen.getByTestId('inbox-refresh').dataset['scanning']).toBe('true');
  });

  it('is started by the button, which also reads the list again', async () => {
    show();
    await screen.findByTestId('inbox-list-empty');
    expect(screen.queryByTestId('inbox-backfill')).toBeNull();
    const reads = callsOf('list_inbox').length;
    fireEvent.click(screen.getByTestId('inbox-refresh'));
    await waitFor(() => expect(callsOf('list_inbox').length).toBeGreaterThan(reads));
    expect(callsOf('trigger_inbox_scan')).toHaveLength(1);
  });
});
