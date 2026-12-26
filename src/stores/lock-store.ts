// Whether the vault is open, and what there is to open.
//
// The core tells of every change (`lock-state-changed`), whoever made it, and answers the
// commands that make one. Both say how many changes there were, so whichever arrives
// first, the store shows the later state. The indicator and everything that needs an open
// vault read it here, so a lock is seen everywhere at once. Nothing locks by itself: only
// the user does, or the end of the app.
//
// No key material and no passphrase is ever kept here.

import { create } from 'zustand';

import type { LockStatus_Serialize, UnlockMode, VaultStatusDto_Serialize } from '../bindings';
import { commands, events } from '../bindings';
import { isOk, latest, listening, settled, type CommandResult } from '../lib/ipc';
import { opensWithKeychain } from '../lib/unlock-mode';

interface LockState {
  // Whether the vault is open. False until the core says otherwise.
  unlocked: boolean;
  // How many times the state has changed in the core, as far as is known here.
  changes: number;
  // How many times the core has locked, also when it was locked already: a file or a
  // passphrase that needs no vault may be on the screen then, and a lock puts it away all
  // the same.
  locks: number;
  // How many identities the open vault has, 0 while locked.
  identityCount: number;
  // What the open vault can be opened with, null while locked. Decides whether the
  // passphrase is asked for before a seed is shown or the protection is changed.
  mode: UnlockMode | null;
  // Whether the disk has confirmed the last change of the open vault.
  isLasting: boolean;
  // Whether the first answer of the core is there.
  hydrated: boolean;
  // Whether the app is trying to open the vault by itself, at startup.
  autoUnlocking: boolean;
  // The vault as it is seen without opening it: whether there is one, what is wrong with
  // it, and what it says it can be opened with, which nothing vouches for yet. Null
  // until the core has answered.
  vaultStatus: VaultStatusDto_Serialize | null;
  // Follow the core until the returned function is called, and open the vault if that
  // takes nothing from the user.
  follow: () => () => void;
  tryAutoUnlock: () => Promise<void>;
  // Look at the vault again. Of two looks the later one is kept; one that fails changes
  // nothing.
  refreshVaultStatus: () => Promise<void>;
  // The ways to an open vault, and the changes of it. The answer goes back to the form
  // that asked, which has something to say about each error.
  //
  // `locks` is how many there were when the user asked for the vault to be open. If they
  // have locked it since, it stays locked, and the answer says so.
  createVault: (
    mode: UnlockMode,
    passphrase: string | null,
    locks: number,
  ) => Promise<CommandResult<LockStatus_Serialize>>;
  unlockPassphrase: (
    passphrase: string,
    locks: number,
  ) => Promise<CommandResult<LockStatus_Serialize>>;
  unlockKeychain: (locks: number) => Promise<CommandResult<LockStatus_Serialize>>;
  changeProtection: (
    mode: UnlockMode,
    current: string | null,
    next: string | null,
  ) => Promise<CommandResult<LockStatus_Serialize>>;
  // Have the disk confirm the last change of the vault after all.
  settle: () => Promise<CommandResult<LockStatus_Serialize>>;
  // Move the vault that does not open out of the way.
  putAside: () => Promise<CommandResult<VaultStatusDto_Serialize>>;
  lock: () => Promise<void>;
  applyStatus: (status: LockStatus_Serialize) => void;
}

export const useLockStore = create<LockState>((set, get) => {
  // The answer of a command that leaves the vault open or locked. The core tells of the
  // same by itself, but not before whoever waits for the command goes on.
  const applied = async (
    command: Promise<CommandResult<LockStatus_Serialize>>,
  ): Promise<CommandResult<LockStatus_Serialize>> => {
    const result = await settled(command);
    if (isOk(result)) get().applyStatus(result.data);
    return result;
  };

  // What the vault looked like before a change that is known already is of no interest:
  // every change is followed by another look.
  const applyVaultStatus = (result: CommandResult<VaultStatusDto_Serialize>): void => {
    if (!isOk(result)) return;
    const { changes, vaultStatus } = get();
    if (result.data.changes < Math.max(changes, vaultStatus?.changes ?? 0)) return;
    set({ vaultStatus: result.data });
  };

  return {
    unlocked: false,
    changes: 0,
    locks: 0,
    identityCount: 0,
    mode: null,
    isLasting: true,
    hydrated: false,
    autoUnlocking: false,
    vaultStatus: null,

    applyStatus: (status) => {
      const known = get().changes;
      if (status.changes < known) return;
      set({
        unlocked: status.unlocked,
        changes: status.changes,
        locks: status.locks,
        identityCount: status.identity_count,
        mode: status.mode,
        isLasting: status.is_lasting,
        hydrated: true,
      });
      if (status.changes > known) void get().refreshVaultStatus();
    },

    refreshVaultStatus: latest(commands.vaultStatus, applyVaultStatus),

    createVault: (mode, passphrase, locks) =>
      applied(commands.createVault(mode, passphrase, locks)),
    unlockPassphrase: (passphrase, locks) => applied(commands.unlockPassphrase(passphrase, locks)),
    unlockKeychain: (locks) => applied(commands.unlockKeychain(locks)),
    changeProtection: (mode, current, next) =>
      applied(commands.changeVaultProtection(mode, current, next)),
    settle: () => applied(commands.settleVault()),

    putAside: async () => {
      const result = await settled(commands.setVaultAside());
      applyVaultStatus(result);
      return result;
    },

    follow: () => {
      let isStopped = false;
      const stop = listening(
        [events.lockStateChanged.listen(({ payload }) => get().applyStatus(payload))],
        async () => {
          const result = await applied(commands.lockStatus());
          // Without an answer it stays locked, which is shown rather than an endless wait.
          if (!isOk(result)) set({ hydrated: true });
          await get().refreshVaultStatus();
          if (!isStopped) await get().tryAutoUnlock();
        },
      );
      return () => {
        isStopped = true;
        stop();
      };
    },

    tryAutoUnlock: async () => {
      const { unlocked, vaultStatus } = get();
      if (unlocked || !opensWithKeychain(vaultStatus?.mode ?? null)) return;

      set({ autoUnlocking: true });
      // Where the keychain does not open it, the window for that says why when the user
      // tries it there.
      await applied(commands.autoUnlock());
      set({ autoUnlocking: false });
    },

    lock: async () => {
      await applied(commands.lock());
    },
  };
});

// Whether everything that needs an open vault is out of reach. The one place that says
// so, for all the surfaces that ask.
export function selectSensitiveDisabled(state: Pick<LockState, 'unlocked'>): boolean {
  return !state.unlocked;
}
