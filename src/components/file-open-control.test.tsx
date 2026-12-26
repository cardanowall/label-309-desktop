// @vitest-environment jsdom

// Opening, watching, saving and closing one file. What matters here is that the core
// is told to let go of every file nobody looks at, and of none that is still used.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';

type EventListener = (event: { payload: unknown }) => void;
const invokeMock = vi.fn();
const listeners = new Map<string, Set<EventListener>>();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
  convertFileSrc: (token: string, protocol: string) => `${protocol}://localhost/${token}`,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, cb: EventListener) => {
    const set = listeners.get(name) ?? new Set<EventListener>();
    set.add(cb);
    listeners.set(name, set);
    return Promise.resolve(() => set.delete(cb));
  },
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { FileOpenControl } from './file-open-control';
import { commands } from '../bindings';
import { renderWithIntl as render } from '../test-support/intl';
import { lockedAfter, lockedStatus, NO_VAULT } from '../test-support/lock-status';
import { openedItem } from '../test-support/opened-item';
import { openScreen } from '../test-support/screen';
import { useDownloadStore } from '../stores/download-store';
import { useLockStore } from '../stores/lock-store';
import { itemAddress, useOpenedStore } from '../stores/opened-store';

const TX = 'ab'.repeat(32);
const RECORD = { tx_hash: TX, sha256: 'cc'.repeat(32) };

function control(itemIdx = 0) {
  return (
    <FileOpenControl
      address={itemAddress(RECORD, itemIdx)}
      command={(downloadId, locks) => commands.openPublicItem(downloadId, RECORD, itemIdx, locks)}
    />
  );
}

// A command that the test ends itself.
function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

function answer(handlers: Record<string, () => Promise<unknown>>): void {
  // Every lock has the window look at the vault again.
  const all: typeof handlers = { vault_status: () => Promise.resolve(NO_VAULT), ...handlers };
  invokeMock.mockImplementation((cmd: string) => all[cmd]?.() ?? Promise.resolve(null));
}

function calls(cmd: string): unknown[] {
  return invokeMock.mock.calls.filter(([name]) => name === cmd).map(([, args]) => args);
}

// The id the window chose for its latest download.
function downloadId(): string {
  const latest = calls('open_public_item').at(-1) as { downloadId: string };
  return latest.downloadId;
}

const SAVED = { written: true, path_basename: 'report.png', bytes_written: '2048' };

// The core tells that the vault was locked.
function lock(): void {
  const payload = lockedAfter(useLockStore.getState());
  act(() => {
    for (const cb of listeners.get('lock-state-changed') ?? []) {
      cb({ payload });
    }
  });
}

let stopEvents: () => void;

beforeEach(async () => {
  invokeMock.mockReset();
  answer({});
  listeners.clear();
  useOpenedStore.setState({ files: {} });
  useDownloadStore.setState({ running: {} });
  answer({ lock_status: () => Promise.resolve(lockedStatus()) });
  const stops = [useDownloadStore.getState().follow(), useLockStore.getState().follow()];
  stopEvents = () => stops.forEach((stop) => stop());
  await waitFor(() => expect(useLockStore.getState().hydrated).toBe(true));
  useLockStore.setState({ unlocked: true });
  invokeMock.mockReset();
});

afterEach(() => {
  cleanup();
  stopEvents();
});

describe('opening', () => {
  it('shows the file by the token the core gave for it', async () => {
    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    render(control());
    // The core opens nothing that was asked for before the last lock.
    useLockStore.setState({ locks: 2 });
    fireEvent.click(screen.getByTestId('file-open'));

    const image = await screen.findByTestId('preview-image');
    expect(image.getAttribute('src')).toContain('token-1');
    expect(calls('open_public_item')).toEqual([
      { downloadId: downloadId(), record: RECORD, itemIdx: 0, locks: 2 },
    ]);
  });

  it('follows its own download and tells how far it is once that is known', async () => {
    answer({ open_public_item: () => deferred().promise });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    const status = await screen.findByTestId('download-status');
    const bar = screen.getByRole('progressbar');
    expect(bar.hasAttribute('aria-valuenow')).toBe(false);
    // Nothing is downloading until the core says so.
    expect(status.getAttribute('data-phase')).toBe('starting');

    const report = (id: string, phase: string, done: string, total: string | null): void =>
      act(() => {
        for (const cb of listeners.get('download-progress-changed') ?? []) {
          cb({ payload: { id, phase, done_bytes: done, total_bytes: total } });
        }
      });
    // Of a size nobody told, what has arrived is still known.
    report(downloadId(), 'downloading', '2048', null);
    expect(status.textContent).toContain('2');
    expect(bar.hasAttribute('aria-valuenow')).toBe(false);
    report(downloadId(), 'downloading', '250', '1000');
    expect(bar.getAttribute('aria-valuenow')).toBe('25');
    report('of-another-file', 'checking', '1000', '1000');
    expect(status.getAttribute('data-phase')).toBe('downloading');
    report(downloadId(), 'checking', '500', '1000');
    expect(status.getAttribute('data-phase')).toBe('checking');
    expect(bar.getAttribute('aria-valuenow')).toBe('50');
  });

  it('stops when it is cancelled, and can be started again', async () => {
    const first = deferred();
    answer({ open_public_item: () => first.promise });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    fireEvent.click(await screen.findByTestId('download-cancel'));
    expect(calls('cancel_download')).toEqual([{ downloadId: downloadId() }]);

    // A cancelled download is the wish of the user, not a failure.
    await act(async () => first.reject({ code: 'cancelled', message: '' }));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByTestId('download-status')).toBeNull();

    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
  });

  it('closes a file that opened in the moment it was cancelled', async () => {
    const late = deferred();
    answer({ open_public_item: () => late.promise });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    fireEvent.click(await screen.findByTestId('download-cancel'));

    await act(async () => late.resolve(openedItem()));
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }]);
    expect(screen.queryByTestId('preview-panel')).toBeNull();
  });

  it('says why a file did not open, and forgets it at the next try', async () => {
    answer({
      open_public_item: () => Promise.reject({ code: 'content-mismatch', message: '' }),
    });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    const failure = await screen.findByTestId('opened-file-failure');
    expect(failure.getAttribute('data-code')).toBe('content-mismatch');

    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    expect(screen.queryByTestId('opened-file-failure')).toBeNull();
  });
});

describe('a call that breaks', () => {
  it('ends the opening as a failure, and the file can be opened again', async () => {
    answer({ open_public_item: () => Promise.reject(new Error('the core is gone')) });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('opened-file-failure');
    expect(screen.queryByTestId('download-status')).toBeNull();
    expect(screen.queryByTestId('file-open')).not.toBeNull();
  });

  it('ends the saving as a failure, and the file can be saved again', async () => {
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => Promise.reject(new Error('the core is gone')),
    });
    render(control());
    fireEvent.click(screen.getByTestId('opened-file-save'));
    const note = await screen.findByTestId('opened-file-saved');
    expect(note.getAttribute('data-outcome')).toBe('failed');
    expect(screen.getByTestId('opened-file-save').hasAttribute('disabled')).toBe(false);
  });
});

describe('closing', () => {
  it('lets go of the file when it is closed, and when its control goes away', async () => {
    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    const { unmount } = render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    fireEvent.click(await screen.findByTestId('preview-close'));
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }]);
    expect(screen.queryByTestId('preview-panel')).toBeNull();

    answer({ open_public_item: () => Promise.resolve(openedItem({ token: 'token-2' })) });
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    unmount();
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }, { token: 'token-2' }]);
  });

  it('stops a download nobody waits for any more', async () => {
    answer({ open_public_item: () => deferred().promise });
    const { unmount } = render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('download-status');
    unmount();
    expect(calls('cancel_download')).toEqual([{ downloadId: downloadId() }]);
  });

  it('drops what is open when the vault locks, which closed it in the core', async () => {
    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');

    lock();
    expect(screen.queryByTestId('preview-panel')).toBeNull();
    expect(calls('close_opened_item')).toEqual([]);

    // A public file needs no vault, so one may be open when a locked app is told to
    // lock. The core closes it all the same.
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    lock();
    expect(screen.queryByTestId('preview-panel')).toBeNull();
  });

  it('lets go of a file closed in the very moment it opened', async () => {
    const opening = deferred();
    answer({ open_public_item: () => opening.promise });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('download-status');
    const address = itemAddress(RECORD, 0);
    // As soon as the download is over, before anything else runs.
    const stop = useOpenedStore.subscribe((now, before) => {
      if (before.files[address]?.downloadId != null && now.files[address]?.downloadId === null) {
        useOpenedStore.getState().close(address);
      }
    });
    await act(async () => opening.resolve(openedItem()));
    stop();
    expect(screen.queryByTestId('preview-panel')).toBeNull();
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }]);
  });

  it('closes only the file opened last when the menu asks', async () => {
    invokeMock.mockImplementation((cmd: string, args: { itemIdx?: number }) =>
      Promise.resolve(
        cmd === 'open_public_item' ? openedItem({ token: `token-of-${args.itemIdx}` }) : null,
      ),
    );
    render(
      <>
        {control(0)}
        {control(1)}
      </>,
    );
    fireEvent.click(screen.getAllByTestId('file-open')[0]!);
    await screen.findByTestId('preview-panel');
    fireEvent.click(screen.getByTestId('file-open'));
    await waitFor(() => expect(screen.getAllByTestId('preview-panel')).toHaveLength(2));

    act(() => useOpenedStore.getState().closeLatest());
    expect(calls('close_opened_item')).toEqual([{ token: 'token-of-1' }]);
    act(() => useOpenedStore.getState().closeLatest());
    expect(calls('close_opened_item')).toEqual([{ token: 'token-of-1' }, { token: 'token-of-0' }]);
  });

  it('keeps the keyboard where the file was', async () => {
    answer({ open_public_item: () => Promise.resolve(openedItem()) });
    render(control());
    const button = screen.getByTestId('file-open');
    button.focus();
    fireEvent.click(button);
    fireEvent.click(await screen.findByTestId('preview-close'));
    const place = screen.getByTestId('file-open-control');
    expect(place.contains(document.activeElement)).toBe(true);
  });
});

describe('saving', () => {
  it('saves the open file without fetching it again, and leaves it open', async () => {
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => Promise.resolve(SAVED),
    });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    fireEvent.click(screen.getByTestId('opened-file-save'));

    expect((await screen.findByTestId('opened-file-saved')).textContent).toContain('report.png');
    expect(calls('save_opened_item')).toEqual([{ token: 'token-1' }]);
    expect(calls('open_public_item')).toHaveLength(1);
    expect(calls('close_opened_item')).toEqual([]);
    expect(screen.queryByTestId('preview-panel')).not.toBeNull();
  });

  it('opens a file only to save it, without showing it', async () => {
    const saving = deferred();
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => saving.promise,
    });
    render(control());
    fireEvent.click(screen.getByTestId('opened-file-save'));
    await waitFor(() => expect(calls('save_opened_item')).toEqual([{ token: 'token-1' }]));
    expect(screen.queryByTestId('preview-panel')).toBeNull();
    expect(calls('close_opened_item')).toEqual([]);

    await act(async () => saving.resolve(SAVED));
    expect(screen.getByTestId('opened-file-saved').getAttribute('data-outcome')).toBe('saved');
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }]);
  });

  it('does not take the file away from a save that is still on', async () => {
    const saving = deferred();
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => saving.promise,
    });
    const { unmount } = render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    fireEvent.click(screen.getByTestId('opened-file-save'));
    unmount();
    expect(calls('close_opened_item')).toEqual([]);

    await act(async () => saving.resolve(SAVED));
    expect(calls('close_opened_item')).toEqual([{ token: 'token-1' }]);
  });

  it.each([
    ['done', () => Promise.resolve(SAVED)],
    ['problem', () => Promise.reject({ code: 'save-failed', message: '' })],
    [null, () => Promise.reject({ code: 'confirmation-denied', message: '' })],
  ])('says %s of a file that was closed while it was saved', async (tone, save) => {
    const saving = deferred();
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => saving.promise.then(save),
    });
    openScreen(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    fireEvent.click(screen.getByTestId('opened-file-save'));
    act(() => useOpenedStore.getState().closeAll());
    await act(async () => saving.resolve(null));
    expect(screen.queryByTestId('toast')?.dataset['tone'] ?? null).toBe(tone);
  });

  it.each([
    ['confirmation-denied', 'declined', 'status'],
    ['save-failed', 'failed', 'alert'],
  ])('tells %s as %s', async (code, outcome, role) => {
    answer({
      open_public_item: () => Promise.resolve(openedItem()),
      save_opened_item: () => Promise.reject({ code, message: '' }),
    });
    render(control());
    fireEvent.click(screen.getByTestId('file-open'));
    await screen.findByTestId('preview-panel');
    fireEvent.click(screen.getByTestId('opened-file-save'));

    const note = await screen.findByTestId('opened-file-saved');
    expect(note.getAttribute('data-outcome')).toBe(outcome);
    expect(note.getAttribute('role')).toBe(role);
    expect(screen.queryByTestId('preview-panel')).not.toBeNull();
  });

  it('saves the file opened last when the menu asks', async () => {
    render(
      <>
        {control(0)}
        {control(1)}
      </>,
    );
    await useOpenedStore.getState().saveLatest();
    expect(calls('save_opened_item')).toEqual([]);

    // The first one is asked for first and is ready last.
    const first = deferred();
    invokeMock.mockImplementation((cmd: string, args: { itemIdx?: number }) => {
      if (cmd !== 'open_public_item') return Promise.resolve(SAVED);
      return args.itemIdx === 0
        ? first.promise
        : Promise.resolve(openedItem({ token: 'token-of-1' }));
    });
    const [one, two] = screen.getAllByTestId('file-open');
    fireEvent.click(one!);
    fireEvent.click(two!);
    await screen.findByTestId('preview-panel');
    await act(async () => first.resolve(openedItem({ token: 'token-of-0' })));
    expect(screen.getAllByTestId('preview-panel')).toHaveLength(2);
    await act(() => useOpenedStore.getState().saveLatest());
    expect(calls('save_opened_item')).toEqual([{ token: 'token-of-0' }]);
  });
});
