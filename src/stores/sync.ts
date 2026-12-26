// How the reading of the active gateway's feed gets on.
//
// The core speaks of the gateway that is active, and of no other, so its last word is
// what is shown. It is public: the feed is read while the vault is locked as well.

import { create } from 'zustand';

import type { SyncStatusDto_Serialize } from '../bindings';
import { commands, events } from '../bindings';
import { follow } from '../lib/ipc';

interface SyncState {
  // Null until the core has said something.
  status: SyncStatusDto_Serialize | null;

  // Follow the status until the returned function is called.
  follow: () => () => void;
  // Read the feed now instead of at the next turn.
  triggerSync: () => Promise<void>;
}

export const useSyncStore = create<SyncState>((set) => ({
  status: null,

  follow: () =>
    follow(events.syncStatusChanged.listen, commands.syncStatus, (status) => set({ status })),

  triggerSync: async () => {
    await commands.triggerSync();
  },
}));
