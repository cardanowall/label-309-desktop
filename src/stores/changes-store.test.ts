// What the screens are told when the core says that something changed.

import { beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { onChange, useChangesStore } from './changes-store';
import { listenerCount, listening, playCore, say } from '../test-support/core';

beforeEach(() => {
  playCore();
});

// Follow the core and note which of the changes the screens are told of.
function noted() {
  const told: string[] = [];
  const stops = (['records', 'feed', 'inbox', 'sent'] as const).map((change) =>
    onChange([change], () => told.push(change)),
  );
  const stop = useChangesStore.getState().follow();
  return {
    // What was told since the last time this was asked.
    since: () => told.splice(0),
    stop: () => {
      stop();
      for (const one of stops) one();
    },
  };
}

// Until everything that waits for nothing else has run.
const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve));

it('has everything read again once the core can be heard, then only what changed', async () => {
  const screens = noted();
  expect(screens.since()).toEqual([]);
  await settle();
  expect(screens.since().sort()).toEqual(['feed', 'inbox', 'records', 'sent']);

  say('records-changed', { another_feed: false });
  expect(screens.since()).toEqual(['records']);
  say('records-changed', { another_feed: true });
  expect(screens.since()).toEqual(['records', 'feed']);
  say('inbox-changed');
  expect(screens.since()).toEqual(['inbox']);
  say('sent-lifecycle-changed');
  expect(screens.since()).toEqual(['sent']);
  screens.stop();
});

it('has read again what it can hear of, while it cannot hear of the rest', async () => {
  vi.spyOn(listening, 'listen').mockImplementationOnce(() => new Promise(() => {}));
  const screens = noted();
  await settle();
  expect(screens.since().sort()).toEqual(['inbox', 'sent']);
  screens.stop();
  vi.restoreAllMocks();
});

it('tells nobody anything after it was stopped, even before it could hear', async () => {
  const screens = noted();
  screens.stop();
  await vi.waitFor(() => expect(listenerCount()).toBe(0));
  expect(screens.since()).toEqual([]);
});

it('tells a screen once when two of the things it shows changed at once', () => {
  let reactions = 0;
  const stop = onChange(['records', 'feed'], () => (reactions += 1));
  useChangesStore.setState((state) => ({ records: state.records + 1, feed: state.feed + 1 }));
  expect(reactions).toBe(1);
  stop();
  useChangesStore.setState((state) => ({ records: state.records + 1 }));
  expect(reactions).toBe(1);
});
