// Sent store: everything the user has published, whichever identity signed it.
//
// The core gives one list of two kinds of rows, the newest first:
//   - LOCAL rows are the publishes made on this device. They carry the lifecycle the
//     gateway reports, and the bytes to compare with those on the chain.
//   - DERIVED rows are records that one of the user's identities signed elsewhere:
//     on another device, on the web, in another client. The core finds them among the
//     records it has and checks the signature itself. A record that is both is given
//     as the local one.
// A row is known by its `row_id`: the `poe_id` of a local one, `chain:<tx_hash>` of a
// derived one.
//
// All of it is public (`requires_unlock:false`), so the screen works while locked.

import { create } from 'zustand';

import type { IpcErrorCode, SentCursorDto, SentDto_Serialize, SentFilterDto } from '../bindings';
import { commands } from '../bindings';
import { onChange } from './changes-store';
import { newDownloadId, useDownloadStore } from './download-store';
import { isOk, settled } from '../lib/ipc';
import { NOTHING_READ, pagedList, type ListState, type ReadingOutcome } from '../lib/paged-list';

// What is open beside the list: a record, by its `row_id`, or a publication that was not
// finished when it was opened. One that has ended since is shown as the record it became.
export type SentSelection =
  | { readonly kind: 'record'; readonly rowId: string }
  | { readonly kind: 'publication'; readonly id: string };

interface SentState extends ListState<SentDto_Serialize> {
  // What the list is searched for, and the identities whose names that finds.
  filter: SentFilterDto;
  selection: SentSelection | null;
  // The publication that is being compared with the chain, or what kept its comparison
  // from an answer. That says nothing about the record. One is compared at a time: the
  // one the user looks at.
  comparison: { readonly poeId: string; readonly state: 'running' | IpcErrorCode } | null;

  // Read the list and keep it current until the returned function is called.
  open: () => () => void;
  // Try the reading again that failed.
  retry: () => Promise<ReadingOutcome>;
  // Read the next page.
  loadMore: () => Promise<ReadingOutcome>;
  setFilter: (filter: SentFilterDto) => Promise<void>;
  select: (selection: SentSelection | null) => void;
  // List everything, whatever was searched for, and open this.
  show: (selection: SentSelection) => void;
  // Compare the bytes of a publication on the chain, taken from a public explorer, with
  // those kept here. Does nothing while that is being done. One that is repeated `quietly`,
  // which the user did not ask for, is not shown until it has an answer.
  compare: (poeId: string, quietly?: boolean) => Promise<void>;
  // Give the comparison up, and forget what came of the last one.
  stopComparing: () => void;
}

// Of the entries of one second, those published from this device come first.
function isSentBelow(place: SentCursorDto, other: SentCursorDto): boolean {
  if (place.sent_at !== other.sent_at) return BigInt(place.sent_at) < BigInt(other.sent_at);
  if (place.source === 'local') return other.source === 'local' && place.poe_id < other.poe_id;
  return other.source === 'local' || BigInt(place.mirror_seq) < BigInt(other.mirror_seq);
}

const EVERYTHING: SentFilterDto = { search: '', identity_ids: [] };

export const useSentStore = create<SentState>((set, get) => {
  // The comparison that is being made, with the id by which it can be cancelled.
  let running: { readonly id: string; readonly poeId: string } | null = null;

  const list = pagedList<SentDto_Serialize, SentCursorDto>({
    read: async (after, limit) => {
      const { filter, selection } = get();
      const open = selection?.kind === 'record' ? selection.rowId : null;
      const result = await commands.listSent(filter, open, after, limit);
      return isOk(result) ? result.data : null;
    },
    idOf: (row) => row.row_id,
    placeOf: (row) => row.place,
    isBelow: isSentBelow,
    show: set,
  });

  return {
    ...NOTHING_READ,
    filter: EVERYTHING,
    selection: null,
    comparison: null,

    open: () => {
      void list.open();
      const stops = [
        onChange(['sent', 'records'], () => void list.refresh()),
        onChange(['feed'], () => void list.open()),
      ];
      return () => {
        for (const stop of stops) stop();
        list.close();
        set({ filter: EVERYTHING });
      };
    },
    retry: list.retry,
    loadMore: list.more,
    setFilter: (filter) => {
      set({ filter });
      return list.replace();
    },
    select: (selection) => set({ selection }),
    show: (selection) => {
      set({ filter: EVERYTHING, selection });
      void list.replace();
    },

    compare: async (poeId, quietly = false) => {
      if (running?.poeId === poeId) {
        if (!quietly) set({ comparison: { poeId, state: 'running' } });
        return;
      }
      const last = get().comparison;
      get().stopComparing();
      const own = { id: newDownloadId(), poeId };
      running = own;
      set({ comparison: quietly ? last : { poeId, state: 'running' } });
      const result = await settled(commands.verifySentChain(own.id, poeId));
      // The row says what came of it.
      if (isOk(result)) await list.refresh();
      if (running !== own) return;
      running = null;
      set({ comparison: isOk(result) ? null : { poeId, state: result.error.code } });
    },
    stopComparing: () => {
      if (running !== null) useDownloadStore.getState().cancel(running.id);
      running = null;
      set({ comparison: null });
    },
  };
});
