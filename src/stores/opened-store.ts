// The files the window has open, each under the address of its record item.
//
// Opening downloads, decrypts and verifies a file in the core and gives a token;
// with it the file is shown, saved and closed. What this store holds is the token
// and what kind of file it is, never the content.
//
// A file lives as long as the control that opened it is on the screen
// ([`useOpenedFile`]): leaving the record cancels a download that is still running
// and closes the file. A lock of the vault closes everything, in the core first.

import { useEffect } from 'react';
import { create } from 'zustand';

import { newDownloadId, useDownloadStore } from './download-store';
import { useLockStore } from './lock-store';
import type { InboxKeyDto, IpcErrorCode, OpenedItemDto_Serialize, RecordKey } from '../bindings';
import { commands } from '../bindings';
import { isOk, settled, type CommandResult } from '../lib/ipc';

// How the last save went.
export type SaveOutcome =
  | { readonly kind: 'saved'; readonly fileName: string }
  // The user said no to the confirmation: their own decision, not an error.
  | { readonly kind: 'declined' }
  | { readonly kind: 'failed' };

export interface OpenedFile {
  // The download that opens it, while it runs.
  readonly downloadId: string | null;
  // The open file that is shown.
  readonly opened: OpenedItemDto_Serialize | null;
  // Why it did not open the last time.
  readonly failure: IpcErrorCode | null;
  // The token of the file that is being saved.
  readonly saving: string | null;
  readonly saved: SaveOutcome | null;
}

const CLOSED: OpenedFile = {
  downloadId: null,
  opened: null,
  failure: null,
  saving: null,
  saved: null,
};

// The command that opens one file, as the download `downloadId`. `locks` is how often the vault had been locked
// when the user asked: a file asked for before a lock does not open after it.
export type OpenCommand = (
  downloadId: string,
  locks: number,
) => Promise<CommandResult<OpenedItemDto_Serialize>>;

interface OpenedState {
  // In the order they were opened, the latest last.
  files: Readonly<Record<string, OpenedFile>>;
  // Open a file and show it. Resolves with whether it is open.
  open: (address: string, command: OpenCommand) => Promise<boolean>;
  // Save a file where the user chooses. One that is not open is opened for this and
  // closed after it, without being shown. Resolves with how it went if that is said nowhere
  // on the screen, because the file was closed meanwhile.
  save: (address: string, command: OpenCommand) => Promise<SaveOutcome | null>;
  // Save the file opened last, for the menu. Nothing happens when none is open.
  saveLatest: () => Promise<SaveOutcome | null>;
  // Stop a running download and stay ready to open again.
  cancel: (address: string) => void;
  // Close a file, whatever it is doing.
  close: (address: string) => void;
  // Close the file opened last, for the menu.
  closeLatest: () => void;
  closeAll: () => void;
}

// Whether a file is shown.
export function hasOpenFile({ files }: Pick<OpenedState, 'files'>): boolean {
  return Object.values(files).some((file) => file.opened !== null);
}

// The address of a file that anyone, or anyone with the passphrase, may open. It is that
// of the record it was opened from: a gateway may give other bytes for the same
// transaction later.
export function itemAddress(record: RecordKey, itemIdx: number): string {
  return `${record.tx_hash}:${record.sha256}:${itemIdx}`;
}

// The address of a file sealed to one of the user's identities. The same file may be
// sealed to two of them, and each opens it with its own key.
export function sealedItemAddress(key: InboxKeyDto): string {
  return `${itemAddress(key.record, key.item_idx)}:${key.slot_idx}:${key.identity_id}`;
}

export const useOpenedStore = create<OpenedState>((set, get) => {
  // Change a file that is still there. A command that ends after its file was closed
  // must not bring it back.
  const update = (address: string, change: Partial<OpenedFile>): void => {
    set((state) => {
      const file = state.files[address];
      if (file === undefined) return state;
      return { files: { ...state.files, [address]: { ...file, ...change } } };
    });
  };

  // Download and open a file, and give it at once to whoever it was opened for: `use`
  // tells what holds it from now on, so there is no moment in which nothing does.
  // Resolves with `null` when it did not open, or nobody waits for it any more: then
  // what was opened is closed.
  const download = async (
    address: string,
    command: OpenCommand,
    use: (opened: OpenedItemDto_Serialize) => Partial<OpenedFile>,
  ): Promise<OpenedItemDto_Serialize | null> => {
    const downloadId = newDownloadId();
    set((state) => ({ files: { ...state.files, [address]: { ...CLOSED, downloadId } } }));
    const { locks } = useLockStore.getState();
    const result = await useDownloadStore.getState().run(downloadId, (id) => command(id, locks));
    if (get().files[address]?.downloadId !== downloadId) {
      if (isOk(result)) letGo(result.data.token);
      return null;
    }
    if (isOk(result)) {
      set((state) => {
        const { [address]: _opening, ...others } = state.files;
        return { files: { ...others, [address]: { ...CLOSED, ...use(result.data) } } };
      });
      return result.data;
    }
    const { code } = result.error;
    update(address, { downloadId: null, failure: code === 'cancelled' ? null : code });
    return null;
  };

  const isBusy = (file: OpenedFile | undefined): boolean =>
    file !== undefined && (file.downloadId !== null || file.saving !== null);

  const letGo = (token: string): void => {
    void settled(commands.closeOpenedItem(token));
  };

  const release = (file: OpenedFile): void => {
    if (file.downloadId !== null) useDownloadStore.getState().cancel(file.downloadId);
    // A save that is on needs the file open and closes it when it ends.
    if (file.opened !== null && file.saving === null) letGo(file.opened.token);
  };

  const latest = (): readonly [string, OpenedFile] | undefined =>
    Object.entries(get().files)
      .filter(([, file]) => file.opened !== null)
      .at(-1);

  // Save the open file that is marked as being saved, and close it if it is not shown.
  const write = async (address: string, token: string): Promise<SaveOutcome | null> => {
    const result = await settled(commands.saveOpenedItem(token));
    const file = get().files[address];
    if (file?.opened?.token !== token) letGo(token);
    let saved: SaveOutcome | null = null;
    if (!isOk(result)) {
      saved = { kind: result.error.code === 'confirmation-denied' ? 'declined' : 'failed' };
    } else if (result.data.written && result.data.path_basename !== null) {
      saved = { kind: 'saved', fileName: result.data.path_basename };
    }
    // It may have been closed, and another one opened in its place, while the user
    // was choosing the folder.
    if (file?.saving !== token) return saved;
    update(address, { saving: null, saved });
    return null;
  };

  const saveOpen = (address: string, token: string): Promise<SaveOutcome | null> => {
    update(address, { saving: token, saved: null });
    return write(address, token);
  };

  return {
    files: {},

    open: async (address, command) => {
      const file = get().files[address];
      if (isBusy(file)) return false;
      if (file !== undefined) release(file);
      return (await download(address, command, (opened) => ({ opened }))) !== null;
    },

    save: async (address, command) => {
      const file = get().files[address];
      if (isBusy(file)) return null;
      if (file !== undefined && file.opened !== null) return saveOpen(address, file.opened.token);
      const opened = await download(address, command, ({ token }) => ({ saving: token }));
      return opened === null ? null : write(address, opened.token);
    },

    saveLatest: async () => {
      const [address, file] = latest() ?? [];
      if (address === undefined || file?.opened == null || isBusy(file)) return null;
      return saveOpen(address, file.opened.token);
    },

    cancel: (address) => {
      const file = get().files[address];
      if (file === undefined || file.downloadId === null) return;
      release(file);
      set((state) => ({ files: { ...state.files, [address]: CLOSED } }));
    },

    close: (address) => {
      const file = get().files[address];
      if (file === undefined) return;
      release(file);
      set((state) => {
        const { [address]: _closed, ...files } = state.files;
        return { files };
      });
    },

    closeLatest: () => {
      const [address] = latest() ?? [];
      if (address !== undefined) get().close(address);
    },

    closeAll: () => {
      Object.values(get().files).forEach(release);
      set({ files: {} });
    },
  };
});

// A lock closed every file in the core before this window heard of it.
useLockStore.subscribe((now, before) => {
  if (now.locks !== before.locks) useOpenedStore.setState({ files: {} });
});

// The file at `address`, closed when the component that shows it goes away or turns
// to another file.
export function useOpenedFile(address: string): OpenedFile {
  const file = useOpenedStore((s) => s.files[address]);
  const close = useOpenedStore((s) => s.close);
  useEffect(() => () => close(address), [address, close]);
  return file ?? CLOSED;
}
