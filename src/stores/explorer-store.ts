// Explorer store: the records of the gateway's feed, as this device has them.
//
// Everything here is PUBLIC (every command is `requires_unlock:false`): browsing, the
// lookup by transaction, the search by content hash or by a file. The store is safe to
// drive while the vault is locked.
//
// Browsing is a paged list, the newest block first. A search, by what is typed or by a
// file, gives one set of rows. Either is asked again when the records change: a new block
// may have more of them, and one that the chain has dropped takes its records with it.
// The record that is open stays open.
//
// The latest question wins: an answer to an earlier one that arrives later is
// dropped.

import { create } from 'zustand';

import type {
  BrowseFilterDto_Deserialize,
  ChosenFileDto,
  RecordSummaryDto_Serialize,
} from '../bindings';
import { commands } from '../bindings';
import { onChange } from './changes-store';
import { isOk, settled, type CommandResult } from '../lib/ipc';
import {
  DROPPED,
  FAILED,
  READ_AGAIN,
  isRecordBelow,
  pagedList,
  recordPlaceOf,
  type ReadingOutcome,
  type RecordPlace,
} from '../lib/paged-list';

// How many rows a search gives at most. A result of exactly this size may be a part
// of a larger one, which the view says.
export const MAX_RESULTS = 200;

// How many characters the beginning of a content hash must have to be searched for.
export const MIN_PREFIX_HEX = 8;

const WHOLE_HASH = /^[0-9a-f]{64}$/;
const HASH_BEGINNING = new RegExp(`^[0-9a-f]{${MIN_PREFIX_HEX},63}$`);

// The browse filter as the renderer holds it: every field is always present and
// an unset one is null. The core also accepts a filter with a field left out,
// which the filter form never builds and does not expect to read back.
export type BrowseFilter = Required<BrowseFilterDto_Deserialize>;

// The empty browse filter — no constraints. The view maps its filter inputs
// (files / signer / block-range / time-window) onto this shape; an unset field
// is null and contributes no clause.
export const EMPTY_BROWSE_FILTER: BrowseFilter = {
  files: null,
  signer: null,
  block_min: null,
  block_max: null,
  time_min: null,
  time_max: null,
};

// What the list shows: all the records there are, those that what is typed in the search
// field names, or those of a file.
export type ExplorerMode = 'browse' | 'search' | 'file';

// A file that was searched for, and the digests of it that a record may have.
export interface SearchedFile {
  readonly name: string;
  readonly sha2_256: string;
  readonly blake2b_256: string;
}

// `unclear` while what is typed is no hash. `notFound` when there is no record of a hash
// that is whole. `failed` when there is no answer; rows that are shown then are from
// before.
export type QueryStatus = 'unclear' | 'loading' | 'ready' | 'notFound' | 'failed';

// What a search found.
type Found = Partial<Pick<ExplorerState, 'file' | 'status' | 'notFoundHash' | 'selectedTx'>> &
  Pick<ExplorerState, 'results' | 'atCap'>;

interface ExplorerState {
  mode: ExplorerMode;
  filter: BrowseFilter;
  // What is typed in the search field.
  search: string;

  // The rows of the current mode, the newest block first.
  results: readonly RecordSummaryDto_Serialize[];
  // The file that was searched for, once it has been read, or null.
  file: SearchedFile | null;
  // Whether a search gave as many rows as it may, so there may be more that a
  // narrower one would show. Browsing has `hasMore` instead.
  atCap: boolean;
  // Whether browsing has another page.
  hasMore: boolean;
  status: QueryStatus;
  // The hash there is no record of. If it is that of a transaction, the record may still
  // be verified from public sources. Null except with `notFound`.
  notFoundHash: string | null;

  // The transaction whose record the detail pane shows, or null.
  selectedTx: string | null;

  // Read the list and keep it current until the returned function is called. What the
  // user searched for before they left the screen is still there when they come back.
  open: () => () => void;
  // Forget what belongs to a gateway that was left, wherever the user is, until the
  // returned function is called.
  followFeed: () => () => void;
  // Browse with this filter, from the newest.
  setFilter: (filter: BrowseFilter) => Promise<void>;
  // Read the next page. Does nothing while something is searched for, or at the end.
  loadMore: () => Promise<ReadingOutcome>;
  // Search for what is typed: the hash of a transaction, or that of a content, whole or
  // its beginning. Without any text all the records are browsed again.
  setSearch: (search: string) => Promise<void>;
  // Search for the content of a file. The core reads and hashes it.
  searchFile: (file: ChosenFileDto) => Promise<void>;
  // Ask the last question again, after it failed.
  retry: () => Promise<ReadingOutcome>;
  // Show the record in this transaction, or none.
  selectRecord: (txHash: string | null) => void;
}

export const useExplorerStore = create<ExplorerState>((set, get) => {
  const nothingFound = {
    results: [],
    file: null,
    atCap: false,
    hasMore: false,
    notFoundHash: null,
  } satisfies Partial<ExplorerState>;

  const browsing = pagedList({
    read: async (after: RecordPlace | null, limit) => {
      const result = await commands.explorerBrowse(get().filter, after, limit);
      return isOk(result) ? result.data : null;
    },
    idOf: (row: RecordSummaryDto_Serialize) => row.tx_hash,
    placeOf: recordPlaceOf,
    isBelow: isRecordBelow,
    show: ({ rows, hasMore, phase }) => set({ results: rows, hasMore, status: phase }),
  });

  // Counts the questions asked of the list; only the latest is answered.
  let question = 0;
  let last = (): Promise<ReadingOutcome> => Promise.resolve(DROPPED);

  // What is searched for, as what the core is asked. Null while nothing is.
  let look: (() => Promise<CommandResult<Found>>) | null = null;
  // The question that is being looked up now.
  let lookingUp: number | null = null;
  // Counts what may have changed what there is to find, and how much of it the last look
  // has seen.
  let changes = 0;
  let seen = 0;

  // Look up what is searched for, and again as long as something changed meanwhile. What is
  // shown stays until there is an answer.
  const lookUp = async (): Promise<ReadingOutcome> => {
    const asked = question;
    let outcome = DROPPED;
    lookingUp = asked;
    while (look !== null) {
      seen = changes;
      const result = await settled(look());
      if (asked !== question) return DROPPED;
      set(
        isOk(result)
          ? { status: 'ready', notFoundHash: null, ...result.data }
          : { status: 'failed' },
      );
      outcome = isOk(result) ? READ_AGAIN : FAILED;
      if (seen === changes) break;
    }
    lookingUp = null;
    return outcome;
  };

  const searchFor = async (wanted: () => Promise<CommandResult<Found>>): Promise<void> => {
    browsing.close();
    question += 1;
    look = wanted;
    last = () => {
      if (get().results.length === 0) set({ status: 'loading' });
      return lookUp();
    };
    set({ ...nothingFound, status: 'loading', selectedTx: null });
    await lookUp();
  };

  const browse = (): Promise<void> => {
    question += 1;
    look = null;
    last = browsing.retry;
    set(nothingFound);
    return browsing.open();
  };

  const asRows = (results: readonly RecordSummaryDto_Serialize[]): Found => ({
    results,
    atCap: results.length >= MAX_RESULTS,
  });

  // The records a whole hash names: the one of the transaction, if it is that of one, and
  // those of the content.
  const named = async (hash: string): Promise<CommandResult<Found>> => {
    const [ofTx, ofContent] = await Promise.all([
      commands.explorerRecord(hash),
      commands.contentHashSearch(hash, false),
    ]);
    if (!isOk(ofTx)) return ofTx;
    if (!isOk(ofContent)) return ofContent;
    const meant = ofTx.data;
    // A hash may be both, and even that of a content of the record in the transaction.
    const all = meant === null ? ofContent.data : [meant, ...ofContent.data];
    const byTx = new Map(all.map((one) => [one.tx_hash, one]));
    const found = { ...asRows(ofContent.data), results: [...byTx.values()] };
    if (found.results.length === 0) {
      return { status: 'ok', data: { ...found, status: 'notFound', notFoundHash: hash } };
    }
    // The record of a transaction is the one that was meant, and is opened when it is
    // found. The user may have opened another one meanwhile.
    const { selectedTx, results } = get();
    const known = new Set(results.map((one) => one.tx_hash));
    const isFound = meant !== null && !known.has(meant.tx_hash);
    return {
      status: 'ok',
      data: { ...found, ...(isFound ? { selectedTx: selectedTx ?? meant.tx_hash } : {}) },
    };
  };

  // The records of a file. It is read once: what is searched for is what was in it then.
  const ofFile = ({ id, name }: ChosenFileDto): (() => Promise<CommandResult<Found>>) => {
    let file: SearchedFile | null = null;
    return async () => {
      if (file === null) {
        const read = await commands.hashFile(id);
        if (!isOk(read)) return read;
        const { sha256_hex: sha2_256, blake2b256_hex: blake2b_256 } = read.data;
        file = { name, sha2_256, blake2b_256 };
      }
      const found = await commands.recordsOfFile(file.sha2_256, file.blake2b_256);
      return isOk(found) ? { status: 'ok', data: { file, ...asRows(found.data) } } : found;
    };
  };

  // Go back to browsing, as if nothing had been searched for.
  const leaveSearch = (): void => {
    if (get().mode === 'browse') return;
    question += 1;
    look = null;
    set({ ...nothingFound, mode: 'browse', search: '', status: 'loading' });
  };

  return {
    mode: 'browse',
    filter: EMPTY_BROWSE_FILTER,
    search: '',
    ...nothingFound,
    status: 'loading',
    selectedTx: null,

    open: () => {
      const follow = (read: () => Promise<void>) => () => {
        changes += 1;
        if (get().mode === 'browse') void read();
        else if (lookingUp !== question) void lookUp();
      };
      follow(browse)();
      const stops = [
        onChange(['records'], follow(browsing.refresh)),
        onChange(['feed'], () => {
          leaveSearch();
          void browse();
        }),
      ];
      return () => {
        for (const stop of stops) stop();
        browsing.close();
      };
    },

    followFeed: () =>
      onChange(['feed'], () => {
        set({ selectedTx: null });
        leaveSearch();
      }),

    setFilter: (filter) => {
      const shown = get().filter;
      const fields = Object.keys(EMPTY_BROWSE_FILTER) as Array<keyof BrowseFilter>;
      if (fields.every((field) => filter[field] === shown[field])) return browsing.refresh();
      // The record that is open may not be among those of the new filter.
      set({ filter, selectedTx: null });
      return browse();
    },

    loadMore: async () => {
      return get().mode === 'browse' ? browsing.more() : DROPPED;
    },

    setSearch: async (search) => {
      const wanted = search.trim().toLowerCase();
      if (wanted === '') {
        if (get().mode === 'browse') return;
        leaveSearch();
        set({ selectedTx: null });
        await browse();
        return;
      }
      set({ mode: 'search', search });
      if (WHOLE_HASH.test(wanted)) {
        await searchFor(() => named(wanted));
      } else if (HASH_BEGINNING.test(wanted)) {
        await searchFor(async () => {
          const found = await commands.contentHashSearch(wanted, true);
          return isOk(found) ? { status: 'ok', data: asRows(found.data) } : found;
        });
      } else {
        browsing.close();
        question += 1;
        look = null;
        last = () => Promise.resolve(DROPPED);
        set({ ...nothingFound, status: 'unclear', selectedTx: null });
      }
    },

    searchFile: (file) => {
      set({ mode: 'file', search: '' });
      return searchFor(ofFile(file));
    },

    retry: () => last(),

    selectRecord: (txHash) => set({ selectedTx: txHash }),
  };
});
