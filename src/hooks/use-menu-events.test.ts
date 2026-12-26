// @vitest-environment jsdom

// What the menu of the app asks of the window.

import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useMenuEvents } from './use-menu-events';
import { usePaletteStore } from '../stores/palette-store';
import { itemAddress, useOpenedStore } from '../stores/opened-store';
import { useRouteStore } from '../stores/route-store';
import { useThemeStore } from '../stores/theme-store';
import { callsOf, listenerCount, playCore, say } from '../test-support/core';
import { TestIntlProvider } from '../test-support/intl';
import { openedItem } from '../test-support/opened-item';

const route = () => useRouteStore.getState();
const choose = (target: string): void => say('menu-navigate', { target });

beforeEach(() => {
  playCore();
  useRouteStore.setState(useRouteStore.getInitialState());
  useOpenedStore.setState(useOpenedStore.getInitialState());
  renderHook(() => useMenuEvents(), { wrapper: TestIntlProvider });
});
afterEach(cleanup);

it('goes to the screen that was chosen', () => {
  for (const target of [
    'sent',
    'drafts',
    'explorer',
    'verify',
    'identities',
    'contacts',
    'settings',
    'compose',
    'inbox',
  ]) {
    choose(target);
    expect(route().route).toBe(target);
  }
});

it('leaves the user where they are for what it does not know', () => {
  choose('not-a-route');
  expect(route().route).toBe('inbox');
});

it('searches the list that is on the screen, or the records of Explorer where there is none', () => {
  for (const [from, to] of [
    ['inbox', 'inbox'],
    ['contacts', 'contacts'],
    ['settings', 'explorer'],
  ] as const) {
    useRouteStore.setState({ route: from, wantsSearch: false });
    choose('search.focus');
    // The field gets the focus, and not the name of the screen.
    expect(route()).toMatchObject({ route: to, wantsSearch: true, announces: false });
  }
});

it('opens the palette and closes it, also when something else is chosen', () => {
  const isOpen = () => usePaletteStore.getState().isOpen;
  choose('palette');
  expect(isOpen()).toBe(true);
  choose('palette');
  expect(isOpen()).toBe(false);

  choose('palette');
  choose('contacts');
  expect(isOpen()).toBe(false);
  expect(route().route).toBe('contacts');
});

it('stops when the window is left', async () => {
  expect(listenerCount('menu-navigate')).toBe(1);
  cleanup();
  await vi.waitFor(() => expect(listenerCount('menu-navigate')).toBe(0));
});

it('shows new versions where they are installed', () => {
  choose('updates');
  expect(route()).toMatchObject({ route: 'settings', settingsSection: 'about' });
});

function openDialog(): HTMLElement {
  const dialog = document.createElement('div');
  dialog.setAttribute('role', 'dialog');
  dialog.dataset['state'] = 'open';
  document.body.append(dialog);
  return dialog;
}

it('takes nobody out of a dialog, whose text would be lost', async () => {
  const dialog = openDialog();
  for (const target of ['sent', 'search.focus', 'palette', 'updates']) choose(target);
  expect(route()).toMatchObject({ route: 'inbox', wantsSearch: false });
  expect(usePaletteStore.getState().isOpen).toBe(false);

  // This changes nothing under it.
  act(() => choose('theme.toggle'));
  expect(useThemeStore.getState().theme).not.toBe('system');

  dialog.dataset['state'] = 'closed';
  choose('sent');
  expect(route().route).toBe('sent');
  dialog.remove();
});

it('lets the menu have what can be done with a file while one is open', async () => {
  const has = (): unknown => callsOf('set_has_open_file').at(-1);
  await vi.waitFor(() => expect(has()).toEqual({ has: false }));
  const address = itemAddress({ tx_hash: 'tx', sha256: 'aa' }, 0);
  await act(async () => {
    await useOpenedStore
      .getState()
      .open(address, () => Promise.resolve({ status: 'ok', data: openedItem() }));
  });
  await vi.waitFor(() => expect(has()).toEqual({ has: true }));
  act(() => useOpenedStore.getState().close(address));
  await vi.waitFor(() => expect(has()).toEqual({ has: false }));
});

it('leaves a file alone that is behind a dialog', async () => {
  const address = itemAddress({ tx_hash: 'tx', sha256: 'aa' }, 0);
  await act(async () => {
    await useOpenedStore
      .getState()
      .open(address, () => Promise.resolve({ status: 'ok', data: openedItem() }));
  });
  const isThere = () => useOpenedStore.getState().files[address] !== undefined;
  const dialog = openDialog();
  act(() => ['file.save', 'file.close'].forEach(choose));
  expect(isThere()).toBe(true);
  expect(callsOf('save_opened_item')).toEqual([]);
  dialog.remove();
  act(() => choose('file.close'));
  expect(isThere()).toBe(false);
});
