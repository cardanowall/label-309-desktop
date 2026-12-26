// The downloads the window has started: opening a file and checking a record
// online. Each may take gigabytes and minutes, so each has an id, chosen here
// before the command is called, by which its progress is followed and by which it
// is cancelled.
//
// Nothing here is secret: an id, a phase, and two byte counts.

import { create } from 'zustand';

import type { DownloadPhaseDto } from '../bindings';
import { commands, events } from '../bindings';
import { listening, settled, type CommandResult } from '../lib/ipc';

export interface DownloadProgress {
  // `starting` until the core tells what it is doing.
  readonly phase: DownloadPhaseDto | 'starting';
  // Byte counts are decimal strings, as everywhere across the IPC boundary.
  readonly doneBytes: string;
  // `null` while the size is not known.
  readonly totalBytes: string | null;
}

interface DownloadState {
  // The running downloads by id.
  running: Readonly<Record<string, DownloadProgress>>;
  // Follow the progress events. Returns the teardown.
  follow: () => () => void;
  // Run `command` as the download `id` and follow it until it ends.
  run: <T>(
    id: string,
    command: (id: string) => Promise<CommandResult<T>>,
  ) => Promise<CommandResult<T>>;
  // Tell the core to stop a download. Its command then ends with `cancelled`.
  cancel: (id: string) => void;
}

const STARTED: DownloadProgress = { phase: 'starting', doneBytes: '0', totalBytes: null };

export function newDownloadId(): string {
  return crypto.randomUUID();
}

export const useDownloadStore = create<DownloadState>((set, get) => ({
  running: {},

  follow: () =>
    listening(
      [
        events.downloadProgressChanged.listen(({ payload }) => {
          // A late event of a download that has ended brings nothing back.
          if (!(payload.id in get().running)) return;
          const progress: DownloadProgress = {
            phase: payload.phase,
            doneBytes: payload.done_bytes,
            totalBytes: payload.total_bytes,
          };
          set((state) => ({ running: { ...state.running, [payload.id]: progress } }));
        }),
      ],
      () => undefined,
    ),

  run: async (id, command) => {
    set((state) => ({ running: { ...state.running, [id]: STARTED } }));
    const result = await settled(command(id));
    set((state) => {
      const { [id]: _ended, ...running } = state.running;
      return { running };
    });
    return result;
  },

  cancel: (id) => {
    void settled(commands.cancelDownload(id));
  },
}));
