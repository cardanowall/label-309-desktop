// The publications that are not finished, as the window follows and steers them.

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { PublicationDto_Serialize } from '../bindings';
import { answer, callsOf, listenerCount, playCore, say } from '../test-support/core';
import { progressOf, publicationDto, publishedDto } from '../test-support/publishing';
import { selectWaiting, usePublicationsStore } from './publications-store';

const store = () => usePublicationsStore.getState();
const refuse = (code: string) => () => Promise.reject({ code, message: code });

// What the user is shown of the publication they continue.
const A = { id: 'a', account: 'account-1', reason: null };

// What the core has.
let kept: PublicationDto_Serialize[];

beforeEach(() => {
  kept = [];
  usePublicationsStore.setState({
    unfinished: [],
    progress: {},
    goingOn: {},
    refused: {},
    ended: {},
  });
  playCore({ publications_list: () => kept, publication_outcome: () => [] });
});

describe('following the publications', () => {
  it('shows what the core has, from the start and after each change, until it stops', async () => {
    kept = [publicationDto('a')];
    const stop = store().follow();
    await vi.waitFor(() => expect(store().unfinished).toEqual(kept));

    kept = [publicationDto('b'), publicationDto('a', { state: 'running' })];
    say('publications-changed');
    await vi.waitFor(() => expect(store().unfinished).toEqual(kept));
    expect(selectWaiting(store())).toBe(1);

    stop();
    await vi.waitFor(() => expect(listenerCount()).toBe(0));
  });

  it('knows how far one is only as long as it runs', async () => {
    const stop = store().follow();
    kept = [publicationDto('a', { state: 'running' })];
    say('publications-changed');
    say('publish-progress-changed', progressOf('a', { done_bytes: '5' }));
    await vi.waitFor(() => expect(store().unfinished).toHaveLength(1));
    expect(store().progress['a']?.done_bytes).toBe('5');

    kept = [publicationDto('a')];
    await store().refresh();
    expect(store().progress).toEqual({});
    stop();
  });
});

it('one whose end a backup has brought becomes the records it is here', async () => {
  kept = [publicationDto('a'), publicationDto('b')];
  await store().refresh();
  kept = [publicationDto('b')];
  answer({ publication_outcome: () => [publishedDto('poe-1')] });
  await store().refresh();
  await vi.waitFor(() =>
    expect(store().ended['a']?.map(({ poe_id }) => poe_id)).toEqual(['poe-1']),
  );
  expect(callsOf('publication_outcome')).toEqual([{ id: 'a' }]);
});

describe('continuing one', () => {
  it('pays what was shown, and tells the records it became', async () => {
    kept = [publicationDto('a')];
    await store().refresh();
    answer({
      publication_continue: () => {
        kept = [];
        return [publishedDto('poe-1')];
      },
    });
    await store().resume({ ...A, reason: 'sealed-copy-lost' }, '120000', 'a passphrase');
    expect(callsOf('publication_continue')).toEqual([
      {
        id: 'a',
        agreed: { price_usd_micros: '120000', account: 'account-1', reason: 'sealed-copy-lost' },
        passphrase: 'a passphrase',
      },
    ]);
    expect(store().ended['a']?.map(({ poe_id }) => poe_id)).toEqual(['poe-1']);
    expect(store().unfinished).toEqual([]);
    expect(JSON.stringify(store())).not.toContain('a passphrase');
  });

  it('says why it did not begin, until the next try', async () => {
    kept = [publicationDto('a', { reason: 'provider-unreachable' })];
    answer({ publication_continue: refuse('wrong-passphrase') });
    await store().resume(A, '120000', 'wrong');
    expect(store().refused['a']).toBe('wrong-passphrase');

    answer({ publication_continue: () => [] });
    await store().resume(A, '120000', 'right');
    expect(store().refused['a']).toBeUndefined();
  });

  it('is over when nothing was lost by the refusal', async () => {
    kept = [publicationDto('a')];
    answer({
      publication_continue: () => {
        kept = [];
        return refuse('file-unavailable')();
      },
    });
    await store().resume(A, '120000', null);
    expect(store().ended).toEqual({ a: null });
    expect(store().refused['a']).toBe('file-unavailable');
  });

  it('does not say twice why it stopped again', async () => {
    kept = [publicationDto('a')];
    answer({
      publication_continue: () => {
        kept = [publicationDto('a', { reason: 'upload-failed' })];
        return refuse('upload-failed')();
      },
    });
    await store().resume(A, '120000', null);
    expect(store().refused).toEqual({});
    expect(store().unfinished[0]?.reason).toBe('upload-failed');
  });
});

describe('one the app asks the gateway about by itself', () => {
  it('ends as the gateway says, published or not', async () => {
    const stop = store().follow();
    await vi.waitFor(() => expect(listenerCount('publication-answered')).toBe(1));
    say('publication-answered', { id: 'a', records: [publishedDto('poe-1')] });
    say('publication-answered', { id: 'b', records: [] });
    expect(store().ended['a']?.map(({ poe_id }) => poe_id)).toEqual(['poe-1']);
    expect(store().ended['b']).toBeNull();
    stop();
  });

  it('is shown as published when that is what became of it before it was given up', async () => {
    kept = [publicationDto('a', { state: 'asking' })];
    answer({
      publication_give_up: () => {
        kept = [];
        return false;
      },
      publication_outcome: () => [publishedDto('poe-1')],
    });
    await store().giveUp('a');
    expect(store().ended['a']?.map(({ poe_id }) => poe_id)).toEqual(['poe-1']);
  });
});

describe('learning the end of one', () => {
  it.each([
    ['it cannot be read', refuse('internal')],
    // The list of the unfinished could not be read, or was read before it began.
    ['the core has it still', () => null],
  ])('says nothing of it when %s', async (_, outcome) => {
    answer({ publications_list: refuse('internal'), publication_outcome: outcome });
    expect(await store().learnEnd('a')).toBe(false);
    expect(store().ended).toEqual({});

    answer({ publication_outcome: () => [] });
    expect(await store().learnEnd('a')).toBe(true);
    expect(store().ended).toEqual({ a: null });
  });
});

describe('cancelling one', () => {
  it('says so when it goes on all the same, until it is over', async () => {
    kept = [publicationDto('a', { state: 'running' })];
    answer({ publication_cancel: () => false });
    await store().cancel('a');
    expect(store().goingOn['a']).toBe(true);

    kept = [];
    await store().refresh();
    expect(store().goingOn).toEqual({});
  });

  it.each([
    ['it stops', 'running', true],
    ['it was over by then', null, false],
  ] as const)('has nothing to say when %s', async (_, state, isCancelled) => {
    kept = state === null ? [] : [publicationDto('a', { state })];
    answer({ publication_cancel: () => isCancelled });
    await store().cancel('a');
    expect(store()).toMatchObject({ goingOn: {}, refused: {} });
  });
});

describe('giving one up', () => {
  it('is the end of it', async () => {
    kept = [publicationDto('a'), publicationDto('b')];
    await store().refresh();
    answer({
      publication_give_up: () => {
        kept = kept.filter(({ id }) => id !== 'a');
        return true;
      },
    });
    await store().giveUp('a');
    expect(store().ended).toEqual({ a: null });
    expect(store().unfinished.map(({ id }) => id)).toEqual(['b']);
  });

  it('leaves those of its records that are published', async () => {
    answer({
      publication_give_up: () => true,
      publication_outcome: () => [publishedDto('poe-1'), publishedDto('poe-2')],
    });
    await store().giveUp('a');
    expect(store().ended['a']).toHaveLength(2);
  });

  it('is the end of it here also while nobody knows what became of it', async () => {
    kept = [publicationDto('a')];
    await store().refresh();
    answer({
      publication_give_up: () => {
        kept = [];
        return true;
      },
      // The gateway has not answered yet, and the core goes on asking.
      publication_outcome: () => null,
    });
    await store().giveUp('a');
    expect(store().ended['a']).toBeNull();
  });

  it('leaves it when the core cannot', async () => {
    kept = [publicationDto('a')];
    answer({ publication_give_up: refuse('already-under-way') });
    await store().giveUp('a');
    expect(store().ended).toEqual({});
    expect(store().refused['a']).toBe('already-under-way');
  });
});
