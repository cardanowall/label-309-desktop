// @vitest-environment jsdom

import { expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { answer, deferred, playCore } from '../test-support/core';
import { readCachedTheme } from '../theme/theme-cache';
import { useThemeStore } from './theme-store';

it('keeps what the user chose before the stored preference was read', async () => {
  const stored = deferred<string>();
  playCore({ get_theme: () => stored.promise, set_theme: () => null });
  const stop = useThemeStore.getState().follow();
  await useThemeStore.getState().setTheme('dark');
  stored.resolve('light');
  await vi.waitFor(() => expect(useThemeStore.getState().hydrated).toBe(true));
  expect(useThemeStore.getState()).toMatchObject({ theme: 'dark', appearance: 'dark' });
  expect(readCachedTheme()).toBe('dark');
  stop();
});

it('says that a choice is not kept, and does not start with it', async () => {
  playCore({ get_theme: () => 'light', set_theme: () => null });
  const { setTheme } = useThemeStore.getState();
  expect(await setTheme('light')).toBe(true);
  answer({
    set_theme: () => {
      throw { code: 'internal', message: '' };
    },
  });
  expect(await setTheme('dark')).toBe(false);
  // It holds until the app is closed.
  expect(useThemeStore.getState().appearance).toBe('dark');
  expect(readCachedTheme()).toBe('light');
});
