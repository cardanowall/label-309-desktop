// Inbox store: the messages the core has found for the user's identities.
//
// It is PUBLIC by construction: rows with a transaction, its place on the chain and the
// trust badge, and how far each identity's search has got. The search itself runs in
// the core under the unlocked session; what it found is shown while locked as well.
//
// The list is paged, the newest block first, and is read again when the core says that
// it changed, which it also does after everything the user does to a message here. The
// unread count in the sidebar follows the same signs on every screen.

import { create } from 'zustand';

import type {
  BlockedSenderDto_Serialize,
  InboxItemDto_Serialize,
  InboxScanStatusDto,
  RecordKey,
} from '../bindings';
import { commands, events } from '../bindings';
import { onChange } from './changes-store';
import { follow, isOk, latest, oneAtATime, settled, type CommandResult } from '../lib/ipc';
import { recordKeyOf } from '../lib/record-key';
import {
  FAILED,
  isRecordBelow,
  NOTHING_READ,
  pagedList,
  READ_AGAIN,
  recordPlaceOf,
  type ListState,
  type ReadingOutcome,
  type RecordPlace,
} from '../lib/paged-list';

// What the screen lists: the messages, only the unread ones, those the user has put away,
// or the senders whose messages are in none of these.
export type InboxScope = 'inbox' | 'unread' | 'dismissed' | 'blocked';

interface InboxState {
  // The messages of the current scope and filter, the newest block first.
  items: readonly InboxItemDto_Serialize[];
  // Whether there are more below them.
  hasMore: boolean;
  // How far the reading of the current scope is, the blocked senders included.
  phase: ListState<unknown>['phase'];
  // How the search for messages gets on, or null until the core has said it.
  scan: InboxScanStatusDto | null;
  // The identity whose messages are listed, or null for all of them.
  activeIdentityId: string | null;
  scope: InboxScope;
  // What the messages are searched for: a part of the name of a contact who signed one, or
  // the beginning of a transaction hash or a key. Empty to list them all.
  search: string;
  // The transaction of the message that is open, or null. Once the list is read it is one
  // of `items`, however far down: one that is not there, or leaves the list, is closed.
  openTx: string | null;
  // How many messages of the `inbox` scope are unread, whichever identity they are for.
  unreadCount: number;
  // The senders whose messages are in neither record scope.
  blockedSenders: readonly BlockedSenderDto_Serialize[];

  // Follow the search and the unread count until the returned function is called.
  follow: () => () => void;
  // Read the current scope and keep it current until the returned function is called.
  open: () => () => void;
  // Read the current scope again.
  refresh: () => Promise<void>;
  // Try the reading again that failed.
  retry: () => Promise<ReadingOutcome>;
  // Read the next page of the messages.
  loadMore: () => Promise<ReadingOutcome>;
  setActiveIdentity: (identityId: string | null) => Promise<void>;
  setScope: (scope: InboxScope) => Promise<void>;
  setSearch: (search: string) => Promise<void>;
  // Open a message, which reads it, or close the one that is open.
  openMessage: (txHash: string | null) => void;
  // List all messages, whatever the list was narrowed to, and open this one of them, if one
  // is meant. It is read once it is there to be seen.
  show: (txHash: string | null) => void;
  // Each of these says whether the core did it.
  // Mark a message read or unread.
  markRead: (message: RecordKey, read: boolean) => Promise<boolean>;
  // Move a message to the `dismissed` scope or back.
  // Put a message away or take it back. When it is open, the one after it is opened in its
  // place, as if the user had gone on to it.
  markDismissed: (message: RecordKey, dismissed: boolean) => Promise<boolean>;
  // Hide everything a sender signed from every scope of messages, or show it again. Goes
  // by the signing key: an unsigned record has no sender to block.
  blockSender: (ed25519Pub: string, blocked: boolean) => Promise<boolean>;
  // Search now instead of at the next turn. Nothing happens while the vault is locked.
  triggerScan: () => Promise<void>;
}

// A message is known by the transaction it came in.
const idOf = (message: InboxItemDto_Serialize): string => message.tx_hash;

const write = oneAtATime();

export const useInboxStore = create<InboxState>((set, get) => {
  // The message that was opened before the list had it.
  let awaited: string | null = null;

  // The message that is being put away. The list may be read again without it before the core
  // has answered, and nothing else is opened in its place until that is certain.
  let leaving: { readonly tx: string; isClosed: boolean } | null = null;

  const readUnreadCount = latest(commands.inboxUnreadCount, (result) => {
    if (isOk(result)) set({ unreadCount: result.data });
  });

  const readBlocked = latest(commands.listBlockedSenders, (result) => {
    if (get().scope !== 'blocked') return;
    set(isOk(result) ? { blockedSenders: result.data, phase: 'ready' } : { phase: 'failed' });
  });

  const messages = pagedList<InboxItemDto_Serialize, RecordPlace>({
    read: async (after, limit) => {
      const { activeIdentityId, scope, search, openTx } = get();
      const result = await commands.listInbox(
        {
          scope: scope === 'dismissed' ? 'dismissed' : 'inbox',
          unread_only: scope === 'unread',
          open: openTx,
          identity_id: activeIdentityId,
          search,
        },
        after,
        limit,
      );
      return isOk(result) ? result.data : null;
    },
    idOf,
    placeOf: recordPlaceOf,
    isBelow: isRecordBelow,
    show: ({ rows, hasMore, phase }) => {
      const { openTx } = get();
      const open = rows.find((row) => idOf(row) === openTx);
      const isThere = open !== undefined || phase !== 'ready';
      set({ items: rows, hasMore, phase, openTx: isThere ? openTx : null });
      if (open !== undefined && idOf(open) === awaited) read(open);
      if (!isThere && leaving !== null && leaving.tx === openTx) leaving.isClosed = true;
    },
  });

  // The user sees the message now.
  const read = (message: InboxItemDto_Serialize): void => {
    awaited = null;
    if (!message.read) void get().markRead(message, true);
  };

  // Read another scope, or the same one narrowed in another way.
  const openScope = (): Promise<void> => {
    if (get().scope !== 'blocked') return messages.open();
    messages.close();
    set({ phase: 'loading', blockedSenders: [] });
    return readBlocked();
  };

  const refresh = (): Promise<void> =>
    get().scope === 'blocked' ? readBlocked() : messages.refresh();

  // Change something in the core, which then says what is to be read again. If it
  // refused, what is shown was not true any more.
  const change = async (command: () => Promise<CommandResult<null>>): Promise<boolean> => {
    if (isOk<null>(await settled(write(command)))) return true;
    await Promise.all([refresh(), readUnreadCount()]);
    return false;
  };

  return {
    items: NOTHING_READ.rows,
    hasMore: NOTHING_READ.hasMore,
    phase: NOTHING_READ.phase,
    scan: null,
    activeIdentityId: null,
    scope: 'inbox',
    search: '',
    openTx: null,
    unreadCount: 0,
    blockedSenders: [],

    follow: () => {
      void readUnreadCount();
      const stops = [
        onChange(['feed'], () => set({ unreadCount: 0 })),
        onChange(['inbox', 'records'], () => void readUnreadCount()),
        follow(events.inboxScanChanged.listen, commands.inboxStatus, (scan) => set({ scan })),
      ];
      return () => {
        for (const stop of stops) stop();
      };
    },

    open: () => {
      void openScope();
      const stops = [
        onChange(['inbox', 'records'], () => void refresh()),
        onChange(['feed'], () => void openScope()),
      ];
      return () => {
        for (const stop of stops) stop();
        messages.close();
        set({ search: '' });
      };
    },

    refresh,
    retry: async () => {
      if (get().scope !== 'blocked') return messages.retry();
      await readBlocked();
      return get().scope === 'blocked' && get().phase === 'ready' ? READ_AGAIN : FAILED;
    },
    loadMore: messages.more,

    setActiveIdentity: (activeIdentityId) => {
      set({ activeIdentityId });
      return openScope();
    },

    setScope: (scope) => {
      set({ scope });
      return openScope();
    },

    setSearch: (search) => {
      set({ search });
      return messages.replace();
    },

    openMessage: (openTx) => {
      awaited = null;
      set({ openTx });
      const { items, scope } = get();
      const message = items.find((item) => idOf(item) === openTx);
      // The list of the unread ones keeps the one that is open. An answer that was asked
      // for without it would close it.
      if (scope === 'unread') void messages.reread();
      if (message !== undefined) read(message);
    },

    show: (openTx) => {
      awaited = openTx;
      set({ scope: 'inbox', activeIdentityId: null, search: '', openTx });
      void openScope();
    },

    markRead: (message, read) => change(() => commands.setInboxRead(recordKeyOf(message), read)),
    markDismissed: async (message, dismissed) => {
      const { items } = get();
      const { tx_hash: tx } = message;
      const index = items.findIndex((item) => idOf(item) === tx);
      const next = items[index + 1] ?? items[index - 1];
      const mine = { tx, isClosed: false };
      leaving = mine;
      const isDone = await change(() =>
        commands.setInboxDismissed(recordKeyOf(message), dismissed),
      );
      if (leaving === mine) leaving = null;
      const { openTx } = get();
      // Unless the user has opened another one meanwhile.
      const isStillOpen = openTx === tx || (mine.isClosed && openTx === null);
      if (isDone && isStillOpen) get().openMessage(next === undefined ? null : idOf(next));
      return isDone;
    },
    blockSender: (ed25519Pub, blocked) =>
      change(() => commands.setSenderBlocked(ed25519Pub, blocked)),

    triggerScan: async () => {
      await commands.triggerInboxScan();
    },
  };
});
