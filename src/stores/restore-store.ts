// A backup that is being restored: which file it is, how far that is, and what came of it.
//
// The backup itself is open in the core, with whatever is secret in it, and a lock of the
// vault puts it away there. It is followed here, and not in a screen, for it goes on
// whatever the user looks at, and they are to see what came of it.

import { create } from 'zustand';

import { useLockStore } from './lock-store';
import type {
  ArchivePreviewDto_Serialize,
  ArchiveTakenDto,
  ChosenFileDto,
  IpcErrorCode,
} from '../bindings';
import { commands } from '../bindings';
import { isErr, isOk, settled } from '../lib/ipc';

export type Restoring = {
  readonly file: ChosenFileDto;
  // The name the core knows this opening of it by. Each has its own, so that nothing that
  // is said of one is taken for another.
  readonly id: string;
} & (
  | {
      // It waits for its passphrase.
      readonly step: 'closed';
      // Why it did not open; `cancelled` when it was open, and is not any more.
      readonly problem: IpcErrorCode | null;
    }
  | { readonly step: 'opening' }
  | {
      readonly step: 'open' | 'taking';
      readonly backup: ArchivePreviewDto_Serialize;
      // Why it was not taken over, or not all of it.
      readonly problem: IpcErrorCode | null;
      readonly isPartlyIn: boolean;
    }
  | { readonly step: 'taken'; readonly taken: ArchiveTakenDto }
);

export interface WantedOfBackup {
  readonly identities: boolean;
  readonly keys: boolean;
  // The signing keys of the contacts who are to be as in the backup.
  readonly contacts: readonly string[];
}

interface RestoreState {
  readonly restoring: Restoring | null;
  // Whether the dialog of the system is open in which the file is chosen.
  readonly isChoosing: boolean;

  // Let the user choose a file, and begin with it. Resolves to why it cannot be opened, if
  // that is so; that nothing was chosen is no reason.
  choose: () => Promise<IpcErrorCode | null>;
  // The passphrase goes to the core and is kept nowhere.
  open: (passphrase: string) => Promise<void>;
  take: (wanted: WantedOfBackup) => Promise<void>;
  // Put it away. Not while it is taken over: that cannot be called back.
  close: () => void;
}

const newId = (): string => crypto.randomUUID();

export const useRestoreStore = create<RestoreState>((set, get) => {
  // The comparison that is being made anew. The core has the backup out for that.
  let comparing: Promise<unknown> = Promise.resolve();

  // It is not open any more, and waits for its passphrase again.
  const waitAgain = (file: ChosenFileDto, problem: IpcErrorCode | null): void =>
    set({ restoring: { file, id: newId(), step: 'closed', problem } });

  // Compare what is in it anew with what is here. Whoever shows it goes on doing so.
  const compareAgain = async (id: string): Promise<void> => {
    const compared = await settled(commands.compareArchive(id));
    const now = get().restoring;
    if (now?.id !== id || (now.step !== 'open' && now.step !== 'taking')) return;
    if (isOk(compared)) set({ restoring: { ...now, backup: compared.data } });
  };

  useLockStore.subscribe((now, before) => {
    const { restoring } = get();
    if (now.locks !== before.locks) {
      if (restoring?.step === 'opening' || restoring?.step === 'open') {
        // The core may have opened it after it had put away everything else.
        if (restoring.step === 'open') void settled(commands.closeArchive(restoring.id));
        waitAgain(restoring.file, 'cancelled');
      }
    } else if (now.unlocked && !before.unlocked && restoring?.step === 'open') {
      // The open vault has the last word about what is in it.
      comparing = compareAgain(restoring.id);
    }
  });

  return {
    restoring: null,
    isChoosing: false,

    choose: async () => {
      if (get().isChoosing || get().restoring?.step === 'taking') return null;
      set({ isChoosing: true });
      const chosen = await settled(commands.chooseArchive());
      set({ isChoosing: false });
      if (isErr(chosen)) return chosen.error.code;
      if (chosen.data !== null) {
        get().close();
        waitAgain(chosen.data, null);
      }
      return null;
    },

    open: async (passphrase) => {
      const now = get().restoring;
      if (now?.step !== 'closed') return;
      const { file } = now;
      const id = newId();
      set({ restoring: { file, id, step: 'opening' } });
      const opened = await settled(commands.openArchive(id, file.id, passphrase));
      if (get().restoring?.id !== id) {
        // The user has left meanwhile, maybe before the core had begun.
        if (isOk(opened)) void settled(commands.closeArchive(id));
      } else if (isOk(opened)) {
        const { data: backup } = opened;
        set({ restoring: { file, id, step: 'open', backup, problem: null, isPartlyIn: false } });
      } else {
        waitAgain(file, opened.error.code);
      }
    },

    take: async ({ identities, keys, contacts }) => {
      const before = get().restoring;
      if (before?.step !== 'open') return;
      const { file, id } = before;
      set({ restoring: { ...before, step: 'taking', problem: null, isPartlyIn: false } });
      await comparing;
      const result = await settled(commands.importArchive(id, identities, keys, [...contacts]));
      if (isOk(result)) {
        set({ restoring: { file, id, step: 'taken', taken: result.data } });
        return;
      }
      // A part of it may be here now. What is shown is what is still to come.
      const compared = await settled(commands.compareArchive(id));
      if (isErr(compared) && compared.error.code === 'cancelled') {
        waitAgain(file, 'cancelled');
        return;
      }
      const backup = isOk(compared) ? compared.data : before.backup;
      const { code: problem } = result.error;
      const isPartlyIn = (backup.identities?.new ?? 0) < (before.backup.identities?.new ?? 0);
      set({ restoring: { file, id, step: 'open', backup, problem, isPartlyIn } });
    },

    close: () => {
      const { restoring } = get();
      if (restoring === null || restoring.step === 'taking') return;
      set({ restoring: null });
      if (restoring.step === 'opening' || restoring.step === 'open') {
        void settled(commands.closeArchive(restoring.id));
      }
    },
  };
});
