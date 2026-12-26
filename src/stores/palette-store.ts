// Whether the command palette is open.

import { create } from 'zustand';

interface PaletteState {
  isOpen: boolean;
  setOpen: (isOpen: boolean) => void;
  // Its shortcut also closes it.
  toggle: () => void;
}

export const usePaletteStore = create<PaletteState>((set) => ({
  isOpen: false,
  setOpen: (isOpen) => set({ isOpen }),
  toggle: () => set(({ isOpen }) => ({ isOpen: !isOpen })),
}));
