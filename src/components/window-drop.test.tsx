// @vitest-environment jsdom

// Files that are dropped on the window. The core tells of a drop once, with its place, and
// the innermost part of the window that takes files has it: the leaves of the Merkle batch,
// the form, and the window itself, which opens the form. The place comes in physical
// pixels.

import { act, cleanup, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type DragListener = (event: { payload: unknown }) => void;
const dragListeners = new Set<DragListener>();

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (listener: DragListener) => {
      dragListeners.add(listener);
      return Promise.resolve(() => dragListeners.delete(listener));
    },
  }),
}));

import { DEFAULT_ROUTE } from '../routes';
import { useComposeStore } from '../stores/compose-store';
import { useRouteStore } from '../stores/route-store';
import { resetComposer } from '../test-support/composer';
import { say } from '../test-support/core';
import { chosen } from '../test-support/publishing';
import { openScreen } from '../test-support/screen';
import { ComposeView } from './compose-view';
import { WindowDrop } from './window-drop';

// jsdom lays nothing out, so each part of the window stands at one place.
const PLACES = {
  elsewhere: 10,
  'compose-privacy-people': 20,
  'compose-merkle-leaves': 30,
  'compose-merkle-file-add': 40,
  'over-the-window': 50,
};
type Place = keyof typeof PLACES;

const at = (place: Place) => ({ x: PLACES[place] * window.devicePixelRatio, y: 0 });
const drop = (name: string, place: Place) =>
  act(() => say('files-dropped', { files: [chosen(name)], ...at(place) }));
const hold = (place: Place) =>
  act(() => {
    for (const listener of [...dragListeners]) {
      listener({ payload: { type: 'over', position: at(place) } });
    }
  });

const form = () => useComposeStore.getState();
const names = (list: 'files' | 'merkleFiles') => form()[list].map(({ name }) => name);
const isOverlaid = () => screen.queryByTestId('window-drop-overlay') !== null;
const route = () => useRouteStore.getState().route;

function openWindow(): void {
  openScreen(
    <>
      <WindowDrop>
        <p data-testid="elsewhere" />
        <ComposeView />
      </WindowDrop>
      <p data-testid="over-the-window" />
    </>,
  );
}

beforeEach(() => {
  dragListeners.clear();
  resetComposer();
  useRouteStore.setState({ route: DEFAULT_ROUTE });
  document.elementFromPoint = (x) => {
    const place = Object.entries(PLACES).find(([, left]) => left === x)?.[0];
    return place === undefined ? null : screen.queryByTestId(place);
  };
});

afterEach(() => {
  cleanup();
  Reflect.deleteProperty(document, 'elementFromPoint');
  Object.defineProperty(window, 'devicePixelRatio', { value: 1, configurable: true });
});

describe('a file that is dropped', () => {
  it.each([1, 2])('goes to what is under it, at %i pixels to a point', async (ratio) => {
    Object.defineProperty(window, 'devicePixelRatio', { value: ratio, configurable: true });
    form().setMerkleEnabled(true);
    openWindow();
    await screen.findByTestId('compose-privacy-people');
    drop('content.bin', 'compose-privacy-people');
    drop('beside.bin', 'compose-merkle-leaves');
    drop('leaf.bin', 'compose-merkle-file-add');
    // Something that covers the window, such as a dialog, takes none.
    drop('stray.bin', 'over-the-window');
    expect(names('files')).toEqual(['content.bin', 'beside.bin']);
    expect(names('merkleFiles')).toEqual(['leaf.bin']);
    expect(route()).toBe(DEFAULT_ROUTE);
  });

  it('leads to the form from every other screen, beside what is composed already', async () => {
    openWindow();
    act(() => form().addFiles([chosen('before.bin')]));
    await screen.findByTestId('compose-file-row');
    drop('new.bin', 'elsewhere');
    expect(route()).toBe('compose');
    expect(names('files')).toEqual(['before.bin', 'new.bin']);
  });

  it('is refused while a record is being published', async () => {
    openWindow();
    await screen.findByTestId('compose-privacy-people');
    act(() => useComposeStore.setState({ publishInFlight: true }));
    drop('during.bin', 'compose-privacy-people');
    expect(names('files')).toEqual([]);
    drop('during.bin', 'elsewhere');
    expect(names('files')).toEqual([]);
    expect(screen.getByTestId('toast').getAttribute('data-tone')).toBe('problem');
    expect(route()).toBe('compose');
  });
});

describe('a file that the app cannot take', () => {
  it('is not left out without a word', async () => {
    openWindow();
    await screen.findByTestId('compose-privacy-people');
    act(() => say('files-not-taken', { name: 'caf\uFFFD.pdf', count: 2 }));
    const toast = screen.getByTestId('toast');
    expect(toast.getAttribute('data-tone')).toBe('problem');
    expect(toast.textContent).toContain('caf\uFFFD.pdf');
  });
});

describe('a file that is held over the window', () => {
  it('shows where it would go', async () => {
    openWindow();
    const add = await screen.findByTestId('compose-file-add');
    const empty = add.textContent;
    hold('elsewhere');
    expect([isOverlaid(), add.textContent]).toEqual([true, empty]);
    hold('compose-privacy-people');
    expect(isOverlaid()).toBe(false);
    expect(add.textContent).not.toBe(empty);
    act(() => {
      for (const listener of [...dragListeners]) listener({ payload: { type: 'leave' } });
    });
    expect([isOverlaid(), add.textContent]).toEqual([false, empty]);
  });
});
