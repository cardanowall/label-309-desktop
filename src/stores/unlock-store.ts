// The dialog that opens the vault. There is one for the whole app: what is typed in it is not
// to go away with the place it was asked for, such as a message that was over meanwhile.

import { create } from 'zustand';

interface UnlockState {
  readonly isOpen: boolean;
  readonly setOpen: (isOpen: boolean) => void;
}

export const useUnlockStore = create<UnlockState>((set) => ({
  isOpen: false,
  setOpen: (isOpen) => set({ isOpen }),
}));

export const askToUnlock = (): void => useUnlockStore.getState().setOpen(true);
