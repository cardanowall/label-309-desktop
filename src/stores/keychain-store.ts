// Whether the system's keychain lets the app have the API keys of the gateways. It is the
// user, asked by the system, who lets the app in or does not. The core asks them once and
// remembers a no, so they are asked again only when they want to be.

import { create } from 'zustand';

import { commands, events } from '../bindings';
import { follow, settled } from '../lib/ipc';

interface KeychainState {
  // Whether a key was needed and could not be had.
  isWithheld: boolean;
  // Whether the user is being asked.
  isAsking: boolean;
  // Follow the core until the returned function is called.
  follow: () => () => void;
  // Have the system ask once more, and wait for the answer. What waits for a key goes on
  // by itself after a yes.
  askAgain: () => Promise<void>;
}

let asking: Promise<void> | null = null;

export const useKeychainStore = create<KeychainState>((set) => ({
  isWithheld: false,
  isAsking: false,

  follow: () =>
    follow(events.keysWithheldChanged.listen, commands.keysWithheld, (isWithheld) =>
      set({ isWithheld }),
    ),

  askAgain: () => {
    asking ??= (async () => {
      set({ isAsking: true });
      await settled(commands.askKeychainAgain());
      asking = null;
      set({ isAsking: false });
    })();
    return asking;
  },
}));
