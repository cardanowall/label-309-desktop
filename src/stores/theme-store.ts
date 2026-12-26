// Theme preference store. Loads the persisted preference from the core, applies
// it to <html>, and writes changes back through the core. It also mirrors the
// preference into a localStorage render cache (read by theme-boot before first
// paint) so the window never flashes the wrong palette on launch; the core stays
// the source of truth and this store reconciles the cache against it on load.
// The colour tokens themselves live in CSS; this store only toggles which
// preference class is present and keeps the persisted value in sync.

import { create } from 'zustand';

import type { Theme } from '../bindings';
import { commands } from '../bindings';
import { isErr, isOk, oneAtATime, settled } from '../lib/ipc';
import { readCachedTheme, writeCachedTheme } from '../theme/theme-cache';
import { applyThemeClasses, resolveAppearance, type HtmlThemeClass } from '../theme/theme-logic';

const DARK_MEDIA_QUERY = '(prefers-color-scheme: dark)';

function systemPrefersDark(): boolean {
  return typeof window !== 'undefined' && typeof window.matchMedia === 'function'
    ? window.matchMedia(DARK_MEDIA_QUERY).matches
    : false;
}

function applyToDocument(theme: Theme): void {
  if (typeof document === 'undefined') return;
  applyThemeClasses(document.documentElement.classList, theme);
}

interface ThemeState {
  // The stored preference. 'system' is the launch default until the core
  // reports otherwise.
  theme: Theme;
  // True once the persisted preference has been read from the core. Until then
  // the UI shows the default rather than flashing the wrong selection.
  hydrated: boolean;
  // The concrete appearance the preference currently resolves to, tracking the
  // OS setting live when the preference is 'system'.
  appearance: HtmlThemeClass;
  // Read the preference, and follow the system's until the returned function is called.
  follow: () => () => void;
  // Change the preference: apply immediately (optimistic) then persist. A
  // persist failure is surfaced via the typed error code by the caller; the
  // applied class is left in place so the UI stays responsive.
  setTheme: (theme: Theme) => Promise<boolean>;
}

const write = oneAtATime();

// How many times the user has chosen. What was read before the last of these is not the
// preference any more.
let choices = 0;

export const useThemeStore = create<ThemeState>((set, get) => ({
  theme: 'system',
  hydrated: false,
  appearance: resolveAppearance('system', systemPrefersDark()),

  follow: () => {
    const before = choices;
    void settled(commands.getTheme()).then((result) => {
      if (choices !== before) {
        set({ hydrated: true });
        return;
      }
      const theme: Theme = isErr(result) ? 'system' : result.data;
      // Reconcile against the first-paint render cache. theme-boot already applied
      // the cached class before render, so re-applying an identical value would be
      // a redundant DOM mutation; only touch the DOM when the authoritative core
      // value differs from what was painted. Either way, refresh the cache so the
      // next launch paints this value.
      if (readCachedTheme() !== theme) {
        applyToDocument(theme);
      }
      writeCachedTheme(theme);
      set({ theme, hydrated: true, appearance: resolveAppearance(theme, systemPrefersDark()) });
    });

    // Keep the resolved appearance current while the preference is 'system'.
    // The colour CSS already reacts to the OS change on its own; this listener
    // only refreshes the JS-visible `appearance` for code that needs it.
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
      return () => {};
    }
    const mql = window.matchMedia(DARK_MEDIA_QUERY);
    const onChange = (): void => {
      set({ appearance: resolveAppearance(get().theme, mql.matches) });
    };
    mql.addEventListener('change', onChange);
    return () => mql.removeEventListener('change', onChange);
  },

  setTheme: async (theme: Theme) => {
    choices += 1;
    applyToDocument(theme);
    set({ theme, appearance: resolveAppearance(theme, systemPrefersDark()) });
    const result = await write(() => settled(commands.setTheme(theme)));
    // The next start paints what is kept, and never first what is not.
    if (isOk(result)) writeCachedTheme(theme);
    return isOk(result);
  },
}));
