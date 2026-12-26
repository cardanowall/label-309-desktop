import { describe, expect, it } from 'vitest';

import { follow, latest, oneAtATime, type CommandResult } from './ipc';
import { deferred } from '../test-support/core';

describe('oneAtATime', () => {
  it('starts a command only when the one before it has ended, however it ended', async () => {
    const write = oneAtATime();
    const happened: string[] = [];
    let endFirst = (): void => {};
    const first = write(async () => {
      happened.push('first begins');
      await new Promise<void>((resolve) => (endFirst = resolve));
      happened.push('first ends');
      throw new Error('broken');
    });
    const second = write(async () => {
      happened.push('second begins');
      return 'kept';
    });
    await Promise.resolve();
    expect(happened).toEqual(['first begins']);

    endFirst();
    await expect(first).rejects.toThrow('broken');
    await expect(second).resolves.toBe('kept');
    expect(happened).toEqual(['first begins', 'first ends', 'second begins']);
  });
});

describe('latest', () => {
  it('shows what the reading that began last has found, whichever ends first', async () => {
    const answers = [deferred<CommandResult<string>>(), deferred<CommandResult<string>>()];
    const shown: unknown[] = [];
    let readings = 0;
    const read = latest(
      () => answers[readings++]!.promise,
      (result) => shown.push(result),
    );
    const both = [read(), read()];

    answers[1]!.resolve({ status: 'ok', data: 'new' });
    answers[0]!.resolve({ status: 'ok', data: 'old' });
    await Promise.all(both);
    expect(shown).toEqual([{ status: 'ok', data: 'new' }]);
  });

  it('ends a reading that was overtaken only when the newer one is shown', async () => {
    const answers = [deferred<CommandResult<string>>(), deferred<CommandResult<string>>()];
    const shown: unknown[] = [];
    let readings = 0;
    const read = latest(
      () => answers[readings++]!.promise,
      (result) => shown.push(result),
    );
    const seenByFirst = read().then(() => shown.length);
    void read();

    answers[0]!.resolve({ status: 'ok', data: 'old' });
    await Promise.resolve();
    answers[1]!.resolve({ status: 'ok', data: 'new' });
    await expect(seenByFirst).resolves.toBe(1);
  });
});

describe('follow', () => {
  // Something of the core that a test speaks for.
  function source() {
    const heard = deferred<() => void>();
    const answer = deferred<CommandResult<string>>();
    const shown: string[] = [];
    let say = (_: string): void => {};
    let isAsked = false;
    let isDetached = false;
    const stop = follow<string>(
      (listener) => {
        say = (payload) => listener({ payload });
        return heard.promise;
      },
      () => {
        isAsked = true;
        return answer.promise;
      },
      (value) => shown.push(value),
    );
    return {
      shown,
      stop,
      say: (value: string) => say(value),
      isAsked: () => isAsked,
      isDetached: () => isDetached,
      startHearing: () => heard.resolve(() => (isDetached = true)),
      answer: (data: string) => answer.resolve({ status: 'ok', data }),
    };
  }

  it('asks only when it can hear, and then shows everything the core says', async () => {
    const core = source();
    await Promise.resolve();
    expect(core.isAsked()).toBe(false);

    core.startHearing();
    await expect.poll(core.isAsked).toBe(true);
    core.answer('first');
    await expect.poll(() => core.shown).toEqual(['first']);
    core.say('second');
    expect(core.shown).toEqual(['first', 'second']);
  });

  it('does not put an answer over what the core said meanwhile', async () => {
    const core = source();
    core.startHearing();
    await expect.poll(core.isAsked).toBe(true);
    core.say('newer');
    core.answer('older');
    await new Promise((resolve) => setTimeout(resolve));
    expect(core.shown).toEqual(['newer']);
  });

  it('shows nothing after it was stopped, even before it could hear', async () => {
    const core = source();
    core.stop();
    core.startHearing();
    core.answer('late');
    core.say('late');
    await expect.poll(core.isDetached).toBe(true);
    expect(core.shown).toEqual([]);
  });
});
