// @vitest-environment jsdom

// Opening a file with a passphrase: where the passphrase goes, and what is left of it.
// Watching, saving and closing the open file are the same for every way of opening one
// and are tested with the plain control.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
  convertFileSrc: (token: string, protocol: string) => `${protocol}://localhost/${token}`,
}));

type EventListener = (event: { payload: unknown }) => void;
const lockListeners = new Set<EventListener>();

vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, cb: EventListener) => {
    if (name === 'lock-state-changed') lockListeners.add(cb);
    return Promise.resolve(() => lockListeners.delete(cb));
  },
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { PassphraseOpenControl } from './passphrase-open-control';
import { renderWithIntl as render } from '../test-support/intl';
import { lockedAfter, lockedStatus, NO_VAULT } from '../test-support/lock-status';
import { openedItem } from '../test-support/opened-item';
import { useLockStore } from '../stores/lock-store';
import { useOpenedStore } from '../stores/opened-store';

const TX = 'ab'.repeat(32);

function answer(handlers: Record<string, () => Promise<unknown>>): void {
  // Every lock has the window look at the vault again.
  const all: typeof handlers = { vault_status: () => Promise.resolve(NO_VAULT), ...handlers };
  invokeMock.mockImplementation((cmd: string) => all[cmd]?.() ?? Promise.resolve(null));
}

function field(): HTMLInputElement | null {
  return screen.queryByTestId('passphrase-open-input') as HTMLInputElement | null;
}

function lock(): void {
  const payload = lockedAfter(useLockStore.getState());
  act(() => {
    for (const cb of lockListeners) cb({ payload });
  });
}

function type(passphrase: string): void {
  fireEvent.change(field()!, { target: { value: passphrase } });
}

let stopEvents: () => void;

beforeEach(async () => {
  invokeMock.mockReset();
  useOpenedStore.setState({ files: {} });
  answer({ lock_status: () => Promise.resolve(lockedStatus()) });
  stopEvents = useLockStore.getState().follow();
  await waitFor(() => expect(useLockStore.getState().hydrated).toBe(true));
  invokeMock.mockReset();
  answer({});
  useLockStore.setState({ unlocked: true });
  render(<PassphraseOpenControl record={{ tx_hash: TX, sha256: 'cc'.repeat(32) }} itemIdx={2} />);
  fireEvent.click(screen.getByTestId('record-item-open-passphrase-2'));
});

afterEach(() => {
  cleanup();
  stopEvents();
});

describe('PassphraseOpenControl', () => {
  it('opens the file with the passphrase and saves it without one', async () => {
    answer({
      open_passphrase_item: () => Promise.resolve(openedItem()),
      save_opened_item: () =>
        Promise.resolve({ written: true, path_basename: 'x.png', bytes_written: '2048' }),
    });
    type('sesame');
    fireEvent.click(screen.getByTestId('passphrase-open-submit'));

    const image = await screen.findByTestId('preview-image');
    expect(image.getAttribute('src')).toContain('token-1');
    expect(field()).toBeNull();
    expect(invokeMock).toHaveBeenCalledWith('open_passphrase_item', {
      downloadId: expect.any(String),
      record: { tx_hash: TX, sha256: 'cc'.repeat(32) },
      itemIdx: 2,
      passphrase: 'sesame',
      locks: 0,
    });

    fireEvent.click(screen.getByTestId('opened-file-save'));
    await screen.findByTestId('opened-file-saved');
    const withPassphrase = invokeMock.mock.calls.filter(([, args]) =>
      JSON.stringify(args).includes('sesame'),
    );
    expect(withPassphrase).toHaveLength(1);
  });

  it('keeps a refused passphrase in the field for another try', async () => {
    answer({ open_passphrase_item: () => Promise.reject({ code: 'wrong-passphrase' }) });
    type('sesane');
    fireEvent.click(screen.getByTestId('passphrase-open-submit'));

    expect((await screen.findByTestId('passphrase-open-error')).getAttribute('role')).toBe('alert');
    expect(field()!.value).toBe('sesane');
    expect(document.activeElement).toBe(field());
    expect(screen.queryByTestId('preview-panel')).toBeNull();
  });

  it('tells a file that could not be downloaded from a wrong passphrase', async () => {
    answer({ open_passphrase_item: () => Promise.reject({ code: 'content-unavailable' }) });
    type('sesame');
    fireEvent.click(screen.getByTestId('passphrase-open-submit'));

    const failure = await screen.findByTestId('opened-file-failure');
    expect(failure.getAttribute('data-code')).toBe('content-unavailable');
    expect(screen.queryByTestId('passphrase-open-error')).toBeNull();
  });

  it('stops the download when the dialog is closed over it', async () => {
    answer({ open_passphrase_item: () => new Promise(() => {}) });
    type('sesame');
    fireEvent.click(screen.getByTestId('passphrase-open-submit'));
    await screen.findByTestId('download-status');
    // The dialog has one Cancel, its own.
    expect(screen.queryByTestId('download-cancel')).toBeNull();
    fireEvent.click(screen.getByTestId('passphrase-open-cancel'));

    await waitFor(() => expect(field()).toBeNull());
    expect(invokeMock).toHaveBeenCalledWith('cancel_download', { downloadId: expect.any(String) });
  });

  it('forgets a typed passphrase when the vault locks', async () => {
    type('typed-but-not-sent');
    lock();
    await waitFor(() => expect(field()).toBeNull());

    // A passphrase needs no vault, so the dialog opens in the locked app, and empty.
    fireEvent.click(screen.getByTestId('record-item-open-passphrase-2'));
    expect(field()!.value).toBe('');

    // A locked app that is told to lock forgets as well.
    type('typed-while-locked');
    lock();
    await waitFor(() => expect(field()).toBeNull());
  });

  it('gives the keyboard back when the dialog closes', async () => {
    fireEvent.click(screen.getByTestId('passphrase-open-cancel'));
    await waitFor(() => expect(field()).toBeNull());
    expect(document.activeElement).toBe(screen.getByTestId('record-item-open-passphrase-2'));

    // The button that opened it is gone once the file is open.
    answer({ open_passphrase_item: () => Promise.resolve(openedItem()) });
    fireEvent.click(screen.getByTestId('record-item-open-passphrase-2'));
    type('sesame');
    fireEvent.click(screen.getByTestId('passphrase-open-submit'));
    await screen.findByTestId('preview-image');
    const place = screen.getByTestId('record-item-passphrase-open-2');
    await waitFor(() => expect(place.contains(document.activeElement)).toBe(true));
  });
});
