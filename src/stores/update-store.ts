// What the core knows of new versions of the app. It is the core that asks, downloads,
// checks and installs, and it tells of every change, whoever made it.

import { create } from 'zustand';

import type { UpdateStatus_Serialize } from '../bindings';
import { commands, events } from '../bindings';
import { follow } from '../lib/ipc';

interface UpdateState {
  // Null until the core has answered.
  status: UpdateStatus_Serialize | null;
  // Read it, and follow the core until the returned function is called.
  follow: () => () => void;
}

export const useUpdateStore = create<UpdateState>((set) => ({
  status: null,
  follow: () =>
    follow(events.updateStatusChanged.listen, commands.updateStatus, (status) => set({ status })),
}));
