// Short messages about what the user has just done, shown over whatever screen they are
// on. An error belongs beside what it is about whenever that is still on the screen; it
// comes here only when it is not.

import { create } from 'zustand';

export interface Toast {
  readonly id: number;
  readonly tone: 'done' | 'problem';
  readonly text: string;
  // One thing to do about it, such as taking it back.
  readonly action?: { readonly label: string; readonly run: () => void };
}

interface ToastState {
  readonly toasts: readonly Toast[];
  say: (toast: Omit<Toast, 'id'>) => number;
  dismiss: (id: number) => void;
}

// More of them at a time would cover the screen.
const MOST = 3;

let last = 0;

export const useToastStore = create<ToastState>((set) => ({
  toasts: [],
  say: (toast) => {
    last += 1;
    const id = last;
    set((state) => ({ toasts: [...state.toasts, { ...toast, id }].slice(-MOST) }));
    return id;
  },
  dismiss: (id) => set((state) => ({ toasts: state.toasts.filter((one) => one.id !== id) })),
}));
