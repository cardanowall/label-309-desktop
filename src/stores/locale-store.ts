// The language of the window.
//
// The core keeps what the user has chosen, and says which language that is: only it knows
// the one of the system. This store loads the texts of that language and gives them to
// `IntlProvider`, so the whole window is shown in it without a reload. There are always
// texts to show: English ones, until the core has answered.
//
// Texts take a while to load, so what was asked for first may be there last. The latest
// choice of the user wins over an earlier one and over what was read before it.

import { create } from 'zustand';

import type { AppLocale, LocalePreference, LocaleSettings } from '../bindings';
import { commands } from '../bindings';
import { isOk, oneAtATime, settled } from '../lib/ipc';
import { type Catalog, enCatalog, loadCatalog } from '../lib/locale-catalog';

interface LocaleState {
  // What the user has chosen, or the language of the system.
  preference: LocalePreference;
  // The language that is, and its texts.
  resolved: AppLocale;
  messages: Catalog;
  // Whether it was read what the user has chosen.
  hydrated: boolean;
  // Read what is kept. The window asks for it before it shows anything, but does not wait
  // long: this is for an answer that came too late for that. Without one it stays English.
  initialize: () => Promise<void>;
  // Choose a language. Resolves to whether the core keeps it. If it does not, the window
  // speaks the language that is kept, as the menu does.
  setLocale: (preference: LocalePreference) => Promise<boolean>;
}

const write = oneAtATime();

export const useLocaleStore = create<LocaleState>((set, get) => {
  // Counts the choices of the user.
  let choices = 0;

  // Speak the language the core has answered with, unless the user has chosen again since
  // it was asked. Resolves to whether its texts are there.
  const speak = async (settings: LocaleSettings, asked: number): Promise<boolean> => {
    const { preference, resolved } = settings;
    try {
      const messages = resolved === get().resolved ? get().messages : await loadCatalog(resolved);
      if (asked === choices) set({ preference, resolved, messages, hydrated: true });
      return true;
    } catch {
      return false;
    }
  };

  const read = async (asked: number): Promise<void> => {
    const kept = await settled(commands.getLocale());
    if (isOk(kept)) await speak(kept.data, asked);
  };

  return {
    preference: 'system',
    resolved: 'en',
    messages: enCatalog,
    hydrated: false,

    initialize: async () => {
      await read(choices);
      set({ hydrated: true });
    },

    setLocale: async (preference) => {
      choices += 1;
      const mine = choices;
      const result = await write(() => settled(commands.setLocale(preference)));
      if (isOk(result)) return speak(result.data, mine);
      // An earlier choice may have been kept and never shown, because of this one.
      await read(mine);
      return false;
    },
  };
});
