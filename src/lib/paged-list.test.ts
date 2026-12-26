// What a paged list shows while its rows change under it. The list read here is a plain
// array, the row with the highest place first.

import { beforeEach, describe, expect, it } from 'vitest';

import { MAX_PAGE_SIZE, PAGE_SIZE, pagedList, type ListState } from './paged-list';

interface Row {
  readonly id: string;
  readonly place: number;
}

// The rows at the places `highest`, `highest - 1`, …, `lowest`.
function rowsOf(highest: number, lowest = 1): Row[] {
  return Array.from({ length: highest - lowest + 1 }, (_, i) => ({
    id: `row-${highest - i}`,
    place: highest - i,
  }));
}

let source: Row[];
let shown: ListState<Row>;
// The readings that wait to be answered, if they are to wait.
let gates: Array<() => void> | null;
let asked: Array<{ after: number | null; limit: number }>;
let failure: 'refused' | 'broken' | null;
// The row that is open, whose place the core gives with every page.
let open: string | null;

function listOfSource() {
  return pagedList<Row, number>({
    read: async (after, limit) => {
      asked.push({ after, limit });
      const below = source.filter((row) => after === null || row.place < after);
      const open_place = source.find((row) => row.id === open)?.place ?? null;
      const answer = { rows: below.slice(0, limit), has_more: below.length > limit, open_place };
      if (gates !== null) await new Promise<void>((resolve) => gates?.push(resolve));
      if (failure === 'broken') throw new Error('the call broke');
      return failure === 'refused' ? null : answer;
    },
    idOf: (row) => row.id,
    placeOf: (row) => row.place,
    isBelow: (place, other) => place < other,
    show: (state) => {
      shown = state;
    },
  });
}

// Let the reading that has waited longest be answered, once there is one.
async function answerNext(): Promise<void> {
  await expect.poll(() => gates?.length).toBeGreaterThan(0);
  gates?.shift()?.();
}

beforeEach(() => {
  source = [];
  shown = { rows: [], hasMore: false, phase: 'loading' };
  gates = null;
  asked = [];
  failure = null;
  open = null;
});

describe('pagedList', () => {
  it('shows a page at a time until the end', async () => {
    source = rowsOf(PAGE_SIZE * 2 + 5);
    const list = listOfSource();

    const opening = list.open();
    expect(shown).toEqual({ rows: [], hasMore: false, phase: 'loading' });
    await opening;
    expect(shown).toEqual({ rows: source.slice(0, PAGE_SIZE), hasMore: true, phase: 'ready' });

    await list.more();
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE * 2));

    await list.more();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });

    asked = [];
    await list.more();
    expect(asked).toEqual([]);
  });

  it('has no more when the last page is full', async () => {
    source = rowsOf(PAGE_SIZE);
    await listOfSource().open();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('keeps every row it showed however many come above them', async () => {
    const list = listOfSource();
    source = rowsOf(PAGE_SIZE * 2);
    await list.open();
    const last = shown.rows.at(-1);

    source = rowsOf(PAGE_SIZE * 5);
    await list.refresh();
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE * 4));
    expect(shown.rows.at(-1)).toEqual(last);
    expect(shown.hasMore).toBe(true);

    await list.more();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('is read down to the row that is open, and no further', async () => {
    source = rowsOf(PAGE_SIZE * 5);
    open = source[PAGE_SIZE * 3 + 10]!.id;
    const list = listOfSource();
    await list.open();
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE * 3 + 11));
    expect(shown.hasMore).toBe(true);

    // One of the first page is there anyway.
    open = source[3]!.id;
    await list.open();
    expect(shown.rows).toHaveLength(PAGE_SIZE);
  });

  it('fills the page up again when rows went away', async () => {
    source = rowsOf(PAGE_SIZE * 3);
    const list = listOfSource();
    await list.open();

    source = source.filter(({ place }) => place % 2 === 0);
    await list.refresh();
    expect(shown).toEqual({ rows: source.slice(0, PAGE_SIZE), hasMore: true, phase: 'ready' });

    source = source.slice(0, 3);
    await list.refresh();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('knows that there is more below the place where it stopped', async () => {
    source = rowsOf(PAGE_SIZE + 50);
    const list = listOfSource();
    await list.open();

    // The second page of this reading reaches the end of what the core has.
    source = rowsOf(PAGE_SIZE + 60);
    await list.refresh();
    expect(shown.rows.at(-1)?.place).toBe(51);
    expect(shown.hasMore).toBe(true);
  });

  it('shows a row that moved once, where it is now', async () => {
    source = rowsOf(PAGE_SIZE + 50);
    const list = listOfSource();
    await list.open();

    // It was the first, and is below the last that was read.
    const moved = { ...source[0]!, place: 0.5 };
    source = [...source.slice(1), moved];
    await list.more();
    expect(shown.rows).toEqual(source);
  });

  it('asks for no more rows at once than the core gives', async () => {
    source = rowsOf(PAGE_SIZE * 6);
    const list = listOfSource();
    await list.open();
    for (let page = 0; page < 4; page += 1) await list.more();
    asked = [];

    await list.refresh();
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE * 5));
    expect(asked.map(({ limit }) => limit)).toEqual([MAX_PAGE_SIZE, MAX_PAGE_SIZE, MAX_PAGE_SIZE]);
  });

  it('gives the page that was asked for while it read from the top', async () => {
    source = rowsOf(PAGE_SIZE * 3);
    const list = listOfSource();
    await list.open();

    gates = [];
    const refreshed = list.refresh();
    const more = list.more();
    await answerNext();
    await answerNext();
    await Promise.all([refreshed, more]);
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE * 2));
  });

  it('reads once for several changes, and again for one that came while it read', async () => {
    source = rowsOf(3);
    const list = listOfSource();
    await list.open();
    asked = [];

    await Promise.all([list.refresh(), list.refresh(), list.refresh()]);
    expect(asked).toHaveLength(1);

    gates = [];
    const early = list.refresh();
    await expect.poll(() => gates?.length).toBe(1);
    source = rowsOf(4);
    const late = [list.refresh(), list.refresh()];
    await answerNext();
    await early;
    expect(shown.rows).toHaveLength(3);
    await answerNext();
    await Promise.all(late);
    expect(shown.rows).toEqual(source);
    expect(asked).toHaveLength(3);
  });

  it('drops what an earlier question brings after another was asked', async () => {
    source = rowsOf(3);
    const list = listOfSource();
    gates = [];
    const earlier = list.open();
    await expect.poll(() => gates?.length).toBe(1);
    source = rowsOf(4);
    // Whoever changes the question again and again has one reading to wait for, and
    // then that of the last question.
    const skipped = list.open();
    const later = list.open();
    expect(asked).toHaveLength(1);

    await answerNext();
    await Promise.all([earlier, skipped]);
    expect(shown).toEqual({ rows: [], hasMore: false, phase: 'loading' });
    await answerNext();
    await later;
    expect(shown.rows).toEqual(source);
    expect(asked).toHaveLength(2);
  });

  it('shows what it has until the rows of the other question are there', async () => {
    source = rowsOf(PAGE_SIZE * 3);
    const list = listOfSource();
    await list.open();
    await list.more();
    const before = shown;

    source = rowsOf(3);
    gates = [];
    const replacing = list.replace();
    expect(shown).toBe(before);
    await answerNext();
    await replacing;
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });

    // It begins at the top, however far down the other one had been read.
    gates = null;
    asked = [];
    source = rowsOf(PAGE_SIZE * 3);
    await list.replace();
    expect(asked).toEqual([{ after: null, limit: PAGE_SIZE }]);
    expect(shown.rows).toHaveLength(PAGE_SIZE);
  });

  it('has no say after it was closed, even if the answer was already on its way', async () => {
    source = rowsOf(3);
    const list = listOfSource();
    gates = [];
    const reading = list.open();
    await expect.poll(() => gates?.length).toBe(1);
    // The answer is there, and whoever waits for it is told of it next.
    gates[0]?.();
    await Promise.resolve();
    list.close();
    shown = { rows: [], hasMore: false, phase: 'ready' };
    await reading;
    expect(shown.phase).toBe('ready');
  });

  it('drops a reading that began before what it asks for changed', async () => {
    source = rowsOf(3);
    const list = listOfSource();
    await list.open();
    gates = [];
    const early = list.refresh();
    await expect.poll(() => gates?.length).toBe(1);
    source = rowsOf(5);
    const late = list.reread();
    gates.shift()?.();
    await expect.poll(() => gates?.length).toBe(1);
    expect(shown.rows).toHaveLength(3);
    gates.shift()?.();
    await Promise.all([early, late]);
    expect(shown.rows).toEqual(source);
  });

  it('drops a page of the list as it was, and reads it of the list as it is', async () => {
    source = rowsOf(PAGE_SIZE * 2);
    const list = listOfSource();
    await list.open();
    gates = [];
    const page = list.more();
    await expect.poll(() => gates?.length).toBe(1);
    // Another row is wanted at the end of the first page than when the page was asked for.
    source = source.filter(({ id }) => id !== 'row-150');
    const reread = list.reread();
    await answerNext();
    await answerNext();
    await reread;
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE));
    await answerNext();
    const kept = source.slice(PAGE_SIZE).map(({ id }) => id);
    expect(await page).toEqual({ kind: 'more', ids: kept });
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('does not read on below rows that could not be read again', async () => {
    source = rowsOf(PAGE_SIZE * 2);
    const list = listOfSource();
    await list.open();

    source = source.filter(({ id }) => id !== 'row-150');
    failure = 'refused';
    await list.refresh();
    expect(await list.more()).toEqual({ kind: 'failed' });
    expect(shown.phase).toBe('failed');
    failure = null;
    await list.retry();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('tells whoever asked what came of it', async () => {
    source = rowsOf(PAGE_SIZE + 3);
    const list = listOfSource();
    expect(await list.more()).toEqual({ kind: 'dropped' });
    await list.open();

    // The first row moved to the last page; it is not one that came.
    const moved = { ...source[0]!, place: 0.5 };
    source = [...source.slice(1), moved];
    expect(await list.more()).toEqual({ kind: 'more', ids: ['row-3', 'row-2', 'row-1'] });

    failure = 'refused';
    await list.refresh();
    failure = null;
    expect(await list.retry()).toEqual({ kind: 'again' });

    gates = [];
    const old = list.retry();
    await expect.poll(() => gates?.length).toBe(1);
    void list.open();
    await answerNext();
    expect(await old).toEqual({ kind: 'dropped' });
  });

  it('tries the reading again that failed', async () => {
    source = rowsOf(PAGE_SIZE * 2);
    const list = listOfSource();
    failure = 'refused';
    await list.open();
    failure = null;
    await list.retry();
    expect(shown.rows).toHaveLength(PAGE_SIZE);

    failure = 'refused';
    await list.more();
    failure = null;
    await list.retry();
    expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
  });

  it('shows and reads nothing after it was closed', async () => {
    source = rowsOf(3);
    const list = listOfSource();
    await list.open();
    list.close();
    expect(shown.rows).toEqual([]);

    gates = [];
    const reading = list.open();
    await expect.poll(() => gates?.length).toBe(1);
    list.close();
    await answerNext();
    await reading;
    expect(shown.rows).toEqual([]);

    asked = [];
    await Promise.all([list.refresh(), list.more()]);
    expect(asked).toEqual([]);
  });

  it.each(['refused', 'broken'] as const)(
    'keeps the rows and can read on after a reading was %s',
    async (how) => {
      source = rowsOf(PAGE_SIZE * 2);
      const list = listOfSource();
      await list.open();

      failure = how;
      await list.more();
      expect(shown).toEqual({ rows: source.slice(0, PAGE_SIZE), hasMore: true, phase: 'failed' });
      await list.refresh();
      expect(shown).toEqual({ rows: source.slice(0, PAGE_SIZE), hasMore: true, phase: 'failed' });

      failure = null;
      await list.more();
      expect(shown).toEqual({ rows: source, hasMore: false, phase: 'ready' });
    },
  );

  it('goes back to one page when it is opened again', async () => {
    source = rowsOf(PAGE_SIZE * 3);
    const list = listOfSource();
    await list.open();
    await list.more();

    await list.open();
    expect(shown.rows).toEqual(source.slice(0, PAGE_SIZE));
  });
});
