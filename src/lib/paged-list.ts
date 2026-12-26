// A list that the core gives page by page, newest first.
//
// The lists of the app (Explorer, Inbox, Sent) grow without end, so a window holds
// the part the user has asked for and reads more on demand. When something in the list
// has changed, it is read again from the top down to the place where it ended before,
// however many rows came in between: new rows never push out the one the user is
// looking at. In the same way it is read down to the row that is open, if the core says where
// that is.
//
// One reading runs at a time. What is asked for meanwhile waits for its turn, and two
// that would read the same are one. After the list was opened again or closed, what was
// read for it before is dropped, for its question is no longer asked. After `reread`
// so is what was being read, and is read again.

// How many rows a page has, and how many the core gives at once at most.
export const PAGE_SIZE = 100;
export const MAX_PAGE_SIZE = 200;

export interface ListState<Row> {
  readonly rows: readonly Row[];
  // Whether the core has more below them.
  readonly hasMore: boolean;
  // `loading` until something was read since the list was opened. `failed` when the
  // last reading did not succeed: the rows, if there are any, are from before it.
  readonly phase: 'loading' | 'ready' | 'failed';
}

export const NOTHING_READ: ListState<never> = { rows: [], hasMore: false, phase: 'loading' };

// What came of a reading that the user asked for.
export type ReadingOutcome =
  // Another question is asked by now, or none.
  | { readonly kind: 'dropped' }
  | { readonly kind: 'failed' }
  // What is shown was read again.
  | { readonly kind: 'again' }
  // The next page, with these rows that were not shown before.
  | { readonly kind: 'more'; readonly ids: readonly string[] };

export const DROPPED: ReadingOutcome = { kind: 'dropped' };
export const FAILED: ReadingOutcome = { kind: 'failed' };
export const READ_AGAIN: ReadingOutcome = { kind: 'again' };

export interface PagedList {
  // Forget what was read and read the first page: another question is asked.
  readonly open: () => Promise<void>;
  // The same, but what is shown stays until the first page of the other list is there.
  readonly replace: () => Promise<void>;
  // Read again what is shown, or the first page if nothing is.
  readonly refresh: () => Promise<void>;
  // The same, when what `read` asks for has changed in a way that leaves the list the
  // same one. What is already being read again is dropped.
  readonly reread: () => Promise<void>;
  // Read the next page. There is none at the end of the list.
  readonly more: () => Promise<ReadingOutcome>;
  // Try the reading again that failed: that of the next page, or of what is shown.
  readonly retry: () => Promise<ReadingOutcome>;
  // Forget what was read, and read nothing until the list is opened again.
  readonly close: () => void;
}

// How the core gives a page.
export interface PageRead<Row, Place> {
  readonly rows: readonly Row[];
  readonly has_more: boolean;
  // Where the row is that is open, if the list has it.
  readonly open_place?: Place | null;
}

export function pagedList<Row, Place>({
  read,
  idOf,
  placeOf,
  isBelow,
  show,
}: {
  // Read up to `limit` rows below `after`, or from the top; null if it failed.
  readonly read: (after: Place | null, limit: number) => Promise<PageRead<Row, Place> | null>;
  // What makes a row the same row when it is read again.
  readonly idOf: (row: Row) => string;
  // Where a row is in the list. A row may move.
  readonly placeOf: (row: Row) => Place;
  readonly isBelow: (place: Place, other: Place) => boolean;
  // Called with every new state of the list.
  readonly show: (state: ListState<Row>) => void;
}): PagedList {
  let state: ListState<Row> = NOTHING_READ;
  // The place of the last row that was read.
  let end: Place | null = null;

  // Counts the questions; a reading for an earlier one has nothing to say.
  let question = 0;
  let isOpen = false;
  // Counts what `reread` was called for, in the same way.
  let version = 0;
  // Whether what is shown could not be read again, so nothing is read on below it.
  let isBehind = false;
  // Whether the next page was asked for and could not be read.
  let lacksPage = false;
  let last: Promise<unknown> = Promise.resolve();
  // The reading from the top that waits for its turn, and the one asked for last.
  let waiting: Promise<ReadingOutcome> | null = null;
  let newest: Promise<ReadingOutcome> = Promise.resolve(DROPPED);
  let readingMore: Promise<ReadingOutcome> | null = null;

  const commit = (next: ListState<Row>): void => {
    state = next;
    show(next);
  };

  const fail = (): ReadingOutcome => {
    commit({ ...state, phase: 'failed' });
    return FAILED;
  };

  // Both readings give null if the list was to be read again meanwhile.
  const readFromTop = async (asked: number): Promise<ReadingOutcome | null> => {
    const wanted = version;
    // The place it is read down to, at least.
    let bottom = end;
    const limit = state.rows.length > PAGE_SIZE ? MAX_PAGE_SIZE : PAGE_SIZE;
    // A row that moves down while the list is being read is read twice; it is where it
    // was seen last.
    const found = new Map<string, Row>();
    let after: Place | null = null;
    let hasMore = true;
    while (
      hasMore &&
      (found.size < PAGE_SIZE || (bottom !== null && after !== null && isBelow(bottom, after)))
    ) {
      const answer: PageRead<Row, Place> | null = await read(after, limit).catch(() => null);
      if (asked !== question) return DROPPED;
      if (wanted !== version) return null;
      if (answer === null) {
        isBehind = true;
        return fail();
      }
      const open = answer.open_place ?? null;
      if (open !== null && (bottom === null || isBelow(open, bottom))) bottom = open;
      for (const row of answer.rows) {
        found.delete(idOf(row));
        found.set(idOf(row), row);
        after = placeOf(row);
      }
      hasMore = answer.has_more && answer.rows.length > 0;
    }
    // The last page may reach further down than the list did.
    const rows = [...found.values()];
    let kept = rows.length;
    while (kept > PAGE_SIZE && (bottom === null || isBelow(placeOf(rows[kept - 1]!), bottom))) {
      kept -= 1;
    }
    hasMore ||= kept < rows.length;
    rows.length = kept;
    end = kept > 0 ? placeOf(rows[kept - 1]!) : null;
    isBehind = false;
    lacksPage = false;
    commit({ rows, hasMore, phase: 'ready' });
    return READ_AGAIN;
  };

  const readBelow = async (asked: number): Promise<ReadingOutcome | null> => {
    if (isBehind) {
      const above = await readFromTop(asked);
      if (above !== READ_AGAIN) {
        lacksPage ||= above === FAILED;
        return above;
      }
    }
    if (!state.hasMore) return { kind: 'more', ids: [] };
    const wanted = version;
    const answer = await read(end, PAGE_SIZE).catch(() => null);
    if (asked !== question) return DROPPED;
    if (wanted !== version) return null;
    if (answer === null) {
      lacksPage = true;
      return fail();
    }
    const known = new Set(state.rows.map(idOf));
    const page = new Set(answer.rows.map(idOf));
    const lowest = answer.rows.at(-1);
    if (lowest !== undefined) end = placeOf(lowest);
    lacksPage = false;
    commit({
      rows: [...state.rows.filter((row) => !page.has(idOf(row))), ...answer.rows],
      hasMore: answer.has_more,
      phase: 'ready',
    });
    return { kind: 'more', ids: [...page].filter((id) => !known.has(id)) };
  };

  // Run `reading` for the question `asked` after those that were asked for before.
  const inTurn = <Outcome>(
    asked: number,
    reading: () => Promise<Outcome>,
  ): Promise<Outcome | ReadingOutcome> => {
    const run = (): Promise<Outcome | ReadingOutcome> =>
      asked === question ? reading() : Promise.resolve(DROPPED);
    const turn = last.then(run, run);
    last = turn;
    return turn;
  };

  const readAgain = (): Promise<ReadingOutcome> => {
    if (!isOpen) return Promise.resolve(DROPPED);
    if (waiting !== null) return waiting;
    const asked = question;
    const reading = inTurn(asked, () => {
      // What changes from here on may be missed by this reading, so it needs another.
      waiting = null;
      return readFromTop(asked);
    }).then((outcome) => outcome ?? newest);
    waiting = reading;
    newest = reading;
    return reading;
  };

  const more = (): Promise<ReadingOutcome> => {
    if (!isOpen) return Promise.resolve(DROPPED);
    if (readingMore !== null) return readingMore;
    const asked = question;
    const readPage = async (): Promise<ReadingOutcome> => {
      const outcome = await inTurn(asked, async () => {
        const came = await readBelow(asked);
        if (came !== null && asked === question) readingMore = null;
        return came;
      });
      // By then the list has been read again, for that was asked for before.
      return outcome ?? readPage();
    };
    readingMore = readPage();
    return readingMore;
  };

  const ask = (): void => {
    question += 1;
    waiting = null;
    readingMore = null;
    end = null;
    isBehind = false;
    lacksPage = false;
    state = NOTHING_READ;
  };

  const forget = (): void => {
    ask();
    show(state);
  };

  const refresh = async (): Promise<void> => {
    await readAgain();
  };

  return {
    open: () => {
      forget();
      isOpen = true;
      return refresh();
    },
    replace: () => {
      ask();
      return refresh();
    },
    refresh,
    reread: () => {
      version += 1;
      return refresh();
    },
    more,
    retry: () => (lacksPage ? more() : readAgain()),
    close: () => {
      if (!isOpen) return;
      isOpen = false;
      forget();
    },
  };
}

// The place of a record among the records: the newest block first, and the later arrival
// first within a second.
export interface RecordPlace {
  readonly block_time: string;
  readonly mirror_seq: string;
}

export function recordPlaceOf({ block_time, mirror_seq }: RecordPlace): RecordPlace {
  return { block_time, mirror_seq };
}

export function isRecordBelow(place: RecordPlace, other: RecordPlace): boolean {
  return place.block_time === other.block_time
    ? BigInt(place.mirror_seq) < BigInt(other.mirror_seq)
    : BigInt(place.block_time) < BigInt(other.block_time);
}
