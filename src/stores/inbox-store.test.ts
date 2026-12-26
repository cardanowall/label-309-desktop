// The Inbox as the window holds it, against a core with messages of its own: what is
// asked for, and what is on the screen after something changed.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useChangesStore } from './changes-store';
import { useInboxStore } from './inbox-store';
import type {
  BlockedSenderDto_Serialize,
  InboxItemDto_Serialize,
  InboxScanStatusDto,
  RecordKey,
} from '../bindings';
import { PAGE_SIZE } from '../lib/paged-list';
import { answer, callsOf, deferred, listenerCount, playCore, say } from '../test-support/core';

const SIGNER = 'cd'.repeat(32);

function message(
  tx_hash: string,
  overrides: Partial<InboxItemDto_Serialize> = {},
): InboxItemDto_Serialize {
  return {
    mirror_seq: '1000',
    tx_hash,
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
    signer_ed25519: SIGNER,
    trust: { kind: 'unverified' },
    ...overrides,
  };
}

const BLOCKED: BlockedSenderDto_Serialize = {
  ed25519_pub: SIGNER,
  blocked_at: '1700000000',
  contact_label: 'Mallory',
  hidden_count: 2,
};

const SCANNING: InboxScanStatusDto = { scanning: true, identities: [] };
const IDLE: InboxScanStatusDto = { scanning: false, identities: [] };

// What the core has. It filters and marks as the real one does, and says so.
let messages: InboxItemDto_Serialize[];
let blocked: BlockedSenderDto_Serialize[];

interface Filter {
  readonly scope: 'inbox' | 'dismissed';
  readonly unread_only: boolean;
  readonly open: string | null;
  readonly identity_id: string | null;
  readonly search: string;
}

function mark(tx: string, marks: Partial<InboxItemDto_Serialize>): null {
  messages = messages.map((one) => (one.tx_hash === tx ? { ...one, ...marks } : one));
  say('inbox-changed');
  return null;
}

const inInbox = (one: InboxItemDto_Serialize): boolean =>
  !one.dismissed && !blocked.some((sender) => sender.ed25519_pub === one.signer_ed25519);

const store = () => useInboxStore.getState();
const listed = (): string[] => store().items.map((one) => one.tx_hash);
const askedFor = () => callsOf('list_inbox').at(-1) as { filter: Filter };

let stops: Array<() => void>;

beforeEach(() => {
  messages = [message('tx-a'), message('tx-b')];
  blocked = [];
  playCore({
    inbox_status: () => IDLE,
    inbox_unread_count: () => messages.filter((one) => inInbox(one) && !one.read).length,
    list_inbox: ({ filter }: { filter: Filter }) => ({
      rows: messages.filter(
        (one) =>
          (filter.scope === 'inbox' ? inInbox(one) : one.dismissed) &&
          (!filter.unread_only || !one.read || one.tx_hash === filter.open) &&
          (filter.identity_id === null ||
            one.recipients.some(({ identity_id }) => identity_id === filter.identity_id)) &&
          one.tx_hash.startsWith(filter.search),
      ),
      has_more: false,
    }),
    list_blocked_senders: () => blocked,
    set_inbox_read: ({ message, read }: { message: RecordKey; read: boolean }) =>
      mark(message.tx_hash, { read }),
    set_inbox_dismissed: ({ message, dismissed }: { message: RecordKey; dismissed: boolean }) =>
      mark(message.tx_hash, { dismissed }),
    set_sender_blocked: ({ blocked: isBlocked }: { blocked: boolean }) => {
      blocked = isBlocked ? [BLOCKED] : [];
      say('inbox-changed');
      return null;
    },
  });
  useInboxStore.setState(useInboxStore.getInitialState());
  stops = [];
});

afterEach(() => {
  for (const stop of stops) stop();
});

// The app runs: the core is heard, and the sidebar shows its count.
async function start(): Promise<void> {
  stops.push(useChangesStore.getState().follow(), store().follow());
  await vi.waitFor(() => expect(store().scan).not.toBeNull());
}

// The user goes to the Inbox.
async function enter(): Promise<() => void> {
  const leave = store().open();
  stops.push(leave);
  await vi.waitFor(() => expect(store().phase).toBe('ready'));
  return leave;
}

describe('the list', () => {
  it('is that of the Inbox, whoever it is for, read or not', async () => {
    await enter();
    expect(listed()).toEqual(['tx-a', 'tx-b']);
    expect(callsOf('list_inbox')).toEqual([
      {
        filter: { scope: 'inbox', unread_only: false, open: null, identity_id: null, search: '' },
        after: null,
        limit: PAGE_SIZE,
      },
    ]);
  });

  it('follows the core while the screen is open, and not after', async () => {
    await start();
    const leave = await enter();

    messages = [message('tx-found'), ...messages];
    say('inbox-changed');
    await vi.waitFor(() => expect(listed()).toEqual(['tx-found', 'tx-a', 'tx-b']));

    messages = messages.slice(1);
    say('records-changed', { another_feed: false });
    await vi.waitFor(() => expect(listed()).toEqual(['tx-a', 'tx-b']));

    leave();
    const reads = callsOf('list_inbox').length;
    say('inbox-changed');
    say('records-changed', { another_feed: true });
    expect(callsOf('list_inbox')).toHaveLength(reads);
  });

  it('is searched, and what is found takes the place of the rest', async () => {
    const leave = await enter();
    const searching = store().setSearch('tx-b');
    expect(listed()).toEqual(['tx-a', 'tx-b']);
    await searching;
    expect(listed()).toEqual(['tx-b']);

    // Whoever comes back sees everything.
    leave();
    await enter();
    expect(store().search).toBe('');
    expect(listed()).toEqual(['tx-a', 'tx-b']);
  });

  it('shows nothing of the gateway before when another one is active', async () => {
    await start();
    await enter();
    const answering = deferred<unknown>();
    answer({ list_inbox: () => answering.promise });

    say('records-changed', { another_feed: true });
    expect(store().phase).toBe('loading');
    expect(listed()).toEqual([]);
    answering.resolve({ rows: [message('tx-other')], has_more: false });
    await vi.waitFor(() => expect(listed()).toEqual(['tx-other']));
  });

  it('keeps what it has when it cannot be read again, says so, and recovers', async () => {
    await enter();
    const { list_inbox } = {
      list_inbox: () => ({ rows: [message('tx-c')], has_more: false }),
    };
    answer({
      list_inbox: () => {
        throw { code: 'db-error', message: '' };
      },
    });
    await store().refresh();
    expect(store().phase).toBe('failed');
    expect(listed()).toEqual(['tx-a', 'tx-b']);

    answer({ list_inbox });
    await store().refresh();
    expect(store().phase).toBe('ready');
    expect(listed()).toEqual(['tx-c']);
  });
});

describe('what the list is narrowed to', () => {
  it('is one identity, or the messages that were dismissed', async () => {
    messages = [
      message('tx-a', { recipients: [{ identity_id: 'id-2', item_idx: 0, slot_idx: '0' }] }),
      message('tx-b', { dismissed: true }),
    ];
    await enter();

    await store().setActiveIdentity('id-2');
    expect(listed()).toEqual(['tx-a']);
    await store().setActiveIdentity(null);
    await store().setScope('dismissed');
    expect(listed()).toEqual(['tx-b']);
  });

  it('is the unread ones of the Inbox when that is chosen', async () => {
    await enter();
    for (const [scope, filter] of [
      ['unread', { scope: 'inbox', unread_only: true }],
      ['dismissed', { scope: 'dismissed', unread_only: false }],
      ['inbox', { scope: 'inbox', unread_only: false }],
    ] as const) {
      await store().setScope(scope);
      expect(askedFor().filter).toMatchObject(filter);
    }
  });

  it('is the senders and no messages in the blocked scope', async () => {
    await start();
    await enter();
    blocked = [BLOCKED];
    const reads = callsOf('list_inbox').length;
    await store().setScope('blocked');
    expect(store().blockedSenders).toEqual([BLOCKED]);
    // Asked again, it shows nothing of the last time.
    void store().setScope('blocked');
    expect(store().blockedSenders).toEqual([]);
    await vi.waitFor(() => expect(store().blockedSenders).toEqual([BLOCKED]));

    await store().blockSender(SIGNER, false);
    await vi.waitFor(() => expect(store().blockedSenders).toEqual([]));
    expect(callsOf('list_inbox')).toHaveLength(reads);
  });

  it('is the last choice, though an answer to an earlier one comes after it', async () => {
    await enter();
    const slow = deferred<unknown>();
    answer({
      list_inbox: ({ filter }: { filter: Filter }) =>
        filter.scope === 'dismissed' ? slow.promise : { rows: [message('tx-in')], has_more: false },
    });
    const first = store().setScope('dismissed');
    await vi.waitFor(() => expect(askedFor().filter.scope).toBe('dismissed'));
    const last = store().setScope('inbox');
    slow.resolve({ rows: [message('tx-out')], has_more: false });
    await first;
    expect(listed()).toEqual([]);
    await last;
    expect(listed()).toEqual(['tx-in']);
  });
});

describe('a message', () => {
  it('is read by being opened, once', async () => {
    await start();
    await enter();
    store().openMessage('tx-a');
    expect(store().openTx).toBe('tx-a');
    await vi.waitFor(() => expect(store().items[0]?.read).toBe(true));
    await vi.waitFor(() => expect(store().unreadCount).toBe(1));

    store().openMessage('tx-a');
    expect(callsOf('set_inbox_read')).toHaveLength(1);
  });

  it('stays among the unread ones while it is open', async () => {
    await start();
    await enter();
    await store().setScope('unread');

    store().openMessage('tx-a');
    await vi.waitFor(() => expect(store().items[0]?.read).toBe(true));
    expect(listed()).toEqual(['tx-a', 'tx-b']);
    expect(store().openTx).toBe('tx-a');

    store().openMessage('tx-b');
    await vi.waitFor(() => expect(listed()).toEqual(['tx-b']));
    expect(store().openTx).toBe('tx-b');
  });

  it('is not closed by an answer from before it was opened', async () => {
    await start();
    await enter();
    await store().setScope('unread');
    // The core answers this one late, when the message is read already.
    const slow = deferred<unknown>();
    const { list_inbox } = { list_inbox: () => slow.promise };
    let isFirst = true;
    answer({
      list_inbox: ({ filter }: { filter: Filter }) => {
        if (isFirst) {
          isFirst = false;
          return list_inbox();
        }
        return {
          rows: messages.filter((one) => !one.read || one.tx_hash === filter.open),
          has_more: false,
        };
      },
    });
    void store().refresh();
    await vi.waitFor(() => expect(isFirst).toBe(false));
    store().openMessage('tx-a');
    await vi.waitFor(() => expect(callsOf('set_inbox_read')).toHaveLength(1));
    slow.resolve({ rows: [message('tx-b')], has_more: false });

    await vi.waitFor(() => expect(store().items[0]?.read).toBe(true));
    expect(store().openTx).toBe('tx-a');
    expect(listed()).toEqual(['tx-a', 'tx-b']);
  });

  it('gives its place to the next one when it is put away, and does not take it back', async () => {
    await start();
    await enter();
    store().openMessage('tx-a');
    await store().markDismissed(message('tx-a'), true);
    await vi.waitFor(() => expect(listed()).toEqual(['tx-b']));
    expect(store().openTx).toBe('tx-b');

    await store().markDismissed(message('tx-a'), false);
    await vi.waitFor(() => expect(listed()).toEqual(['tx-a', 'tx-b']));
    expect(store().openTx).toBe('tx-b');

    // There is nothing in the place of the last one.
    await store().markDismissed(message('tx-a'), true);
    await store().markDismissed(message('tx-b'), true);
    await vi.waitFor(() => expect(listed()).toEqual([]));
    expect(store().openTx).toBeNull();
  });

  it('is shown among all, whatever the list was narrowed to', async () => {
    await start();
    await enter();
    await store().setScope('dismissed');
    await store().setSearch('tx-c');
    await store().setActiveIdentity('id-2');

    store().show('tx-b');
    await vi.waitFor(() => expect(listed()).toEqual(['tx-a', 'tx-b']));
    expect(store()).toMatchObject({ scope: 'inbox', openTx: 'tx-b' });
    await vi.waitFor(() => expect(store().items[1]?.read).toBe(true));

    // Of several that came together none is meant, only the list they are in.
    await store().setScope('dismissed');
    store().show(null);
    await vi.waitFor(() => expect(listed()).toEqual(['tx-a', 'tx-b']));
    expect(store().openTx).toBeNull();
  });

  it('can be asked for before the list is read, and is not there if the list has none', async () => {
    await start();
    store().show('tx-b');
    await enter();
    expect(store().openTx).toBe('tx-b');

    store().show('tx-gone');
    await vi.waitFor(() => expect(store().openTx).toBeNull());
    expect(callsOf('set_inbox_read')).toEqual([
      { message: { tx_hash: 'tx-b', sha256: 'cc'.repeat(32) }, read: true },
    ]);
  });

  it('is waited for, and read only when it is there to be seen', async () => {
    await start();
    answer({ list_inbox: () => Promise.reject({ code: 'internal', message: 'x' }) });
    store().show('tx-b');
    stops.push(store().open());
    await vi.waitFor(() => expect(store().phase).toBe('failed'));
    expect(store().openTx).toBe('tx-b');
    expect(callsOf('set_inbox_read')).toEqual([]);

    answer({ list_inbox: () => ({ rows: messages, has_more: false }) });
    await store().retry();
    expect(store().openTx).toBe('tx-b');
    expect(callsOf('set_inbox_read')).toEqual([
      { message: { tx_hash: 'tx-b', sha256: 'cc'.repeat(32) }, read: true },
    ]);
  });

  it('goes when its sender is blocked', async () => {
    await start();
    await enter();
    await store().blockSender(SIGNER, true);
    expect(callsOf('set_sender_blocked')).toEqual([{ ed25519Pub: SIGNER, blocked: true }]);
    await vi.waitFor(() => expect(listed()).toEqual([]));
    await vi.waitFor(() => expect(store().unreadCount).toBe(0));
  });

  it('is shown as it is when a change of it was refused', async () => {
    await enter();
    answer({
      set_inbox_dismissed: () => {
        throw { code: 'not-found', message: '' };
      },
    });
    messages = [message('tx-b')];
    await store().markDismissed(message('tx-a'), true);
    expect(listed()).toEqual(['tx-b']);
    // The count in the sidebar was no truer than the list.
    expect(store().unreadCount).toBe(1);
  });

  it('gives its place to the next one only when it was put away', async () => {
    await start();
    await enter();
    store().openMessage('tx-a');
    const [refused, done] = [deferred<unknown>(), deferred<unknown>()];
    answer({ set_inbox_dismissed: () => refused.promise });
    const putAway = store().markDismissed(message('tx-a'), true);
    // The chain dropped it meanwhile, and so there is nothing to put away.
    messages = [message('tx-b')];
    say('records-changed', { another_feed: false });
    await vi.waitFor(() => expect(listed()).toEqual(['tx-b']));
    refused.reject({ code: 'not-found', message: 'x' });
    expect(await putAway).toBe(false);
    expect(store().openTx).toBeNull();
    expect(messages[0]?.read).toBe(false);

    messages = [message('tx-a', { read: true }), message('tx-b')];
    await store().refresh();
    store().openMessage('tx-a');
    answer({ set_inbox_dismissed: () => done.promise });
    const again = store().markDismissed(message('tx-a'), true);
    messages = [message('tx-b')];
    say('inbox-changed');
    await vi.waitFor(() => expect(listed()).toEqual(['tx-b']));
    done.resolve(null);
    expect(await again).toBe(true);
    expect(store().openTx).toBe('tx-b');
  });

  it('ends as the last click says', async () => {
    const done: boolean[] = [];
    answer({
      set_inbox_read: async ({ read }: { read: boolean }) => {
        // The first takes longer.
        if (read) await new Promise((resolve) => setTimeout(resolve, 5));
        done.push(read);
        return null;
      },
    });
    await Promise.all([
      store().markRead(message('tx-a'), true),
      store().markRead(message('tx-a'), false),
    ]);
    expect(done).toEqual([true, false]);
  });
});

describe('the whole app', () => {
  it('knows how many are unread and how the search gets on, on every screen', async () => {
    await start();
    await vi.waitFor(() => expect(store().unreadCount).toBe(2));
    expect(store().scan).toEqual(IDLE);

    say('inbox-scan-changed', SCANNING);
    expect(store().scan).toEqual(SCANNING);
    messages = [message('tx-c'), ...messages];
    say('inbox-changed');
    await vi.waitFor(() => expect(store().unreadCount).toBe(3));
    expect(callsOf('list_inbox')).toEqual([]);

    for (const stop of stops.splice(0)) stop();
    await vi.waitFor(() => expect(listenerCount()).toBe(0));
  });

  it('counts nothing of a gateway that was left', async () => {
    await start();
    await vi.waitFor(() => expect(store().unreadCount).toBe(2));
    const counting = deferred<unknown>();
    answer({ inbox_unread_count: () => counting.promise });
    say('records-changed', { another_feed: true });
    expect(store().unreadCount).toBe(0);
    counting.resolve(1);
    await vi.waitFor(() => expect(store().unreadCount).toBe(1));
  });

  it('has the search begin now', async () => {
    await store().triggerScan();
    expect(callsOf('trigger_inbox_scan')).toHaveLength(1);
  });
});
