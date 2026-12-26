// @vitest-environment jsdom

import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useCopy } from './use-copy';
import { useToastStore } from '../stores/toast-store';
import { playClipboard, refuseCopies } from '../test-support/clipboard';
import { TestIntlProvider } from '../test-support/intl';

let copied: string[];

beforeEach(() => {
  vi.useFakeTimers();
  copied = playClipboard();
  useToastStore.setState({ toasts: [] });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const show = () => renderHook(() => useCopy(), { wrapper: TestIntlProvider });

it('says that something was copied for a while, counted from the last time', async () => {
  const { result } = show();
  act(() => result.current.copy('a value'));
  await wait(0);
  await wait(1000);
  expect(copied).toEqual(['a value']);
  expect(result.current.isCopied).toBe(true);
  act(() => result.current.copy('a value'));
  await wait(0);
  await wait(1000);
  expect(result.current.isCopied).toBe(true);
  await wait(1000);
  expect(result.current.isCopied).toBe(false);
  expect(useToastStore.getState().toasts).toEqual([]);
});

it('leaves nothing running when what shows it goes away', async () => {
  const { result, unmount } = show();
  act(() => result.current.copy('a value'));
  await wait(0);
  expect(vi.getTimerCount()).toBe(1);
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});

it('tells the user that something could not be copied', async () => {
  refuseCopies();
  const { result } = show();
  act(() => result.current.copy('a value'));
  await wait(0);
  expect(result.current.isCopied).toBe(false);
  expect(useToastStore.getState().toasts).toMatchObject([{ tone: 'problem' }]);
  const seed = renderHook(() => useCopy({ problem: 'Write it down.' }), {
    wrapper: TestIntlProvider,
  });
  act(() => seed.result.current.copy('a seed'));
  await wait(0);
  expect(useToastStore.getState().toasts.at(-1)).toMatchObject({ text: 'Write it down.' });
});
