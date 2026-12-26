// First-paint render cache for the theme preference.
//
// The Rust core stays the source of truth for the persisted theme, but reading
// it is an async IPC round-trip that only resolves after React mounts — too late
// to avoid a flash of the wrong palette (a saved 'light' on a dark OS, or the
// reverse). To paint the right palette on the very first frame, the last-known
// preference is mirrored into localStorage (a non-secret UI hint, NOT the
// authority) so a tiny synchronous bootstrap can apply the matching class before
// the first paint. The store reconciles this cache against the core on load.
//
// This carries no secret material: it is a single enum value ('light' | 'dark' |
// 'system'), the same value the user picks in Settings.

import type { Theme } from '../bindings';

// localStorage key for the cached preference. Prefixed so it never collides with
// any other app key.
export const THEME_CACHE_KEY = 'cw-desktop-theme';

function isTheme(value: unknown): value is Theme {
  return value === 'light' || value === 'dark' || value === 'system';
}

// Read the cached preference, or null when absent/invalid/unavailable. Never
// throws: a private-mode or disabled localStorage just means "no hint", and the
// store still loads the authoritative value from the core.
export function readCachedTheme(): Theme | null {
  if (typeof localStorage === 'undefined') return null;
  try {
    const raw = localStorage.getItem(THEME_CACHE_KEY);
    return isTheme(raw) ? raw : null;
  } catch {
    return null;
  }
}

// Mirror the preference into the cache. Best-effort: a write failure (quota,
// private mode) is non-fatal — the core remains authoritative, only the
// first-paint hint is skipped on the next launch.
export function writeCachedTheme(theme: Theme): void {
  if (typeof localStorage === 'undefined') return;
  try {
    localStorage.setItem(THEME_CACHE_KEY, theme);
  } catch {
    // Ignore — the cache is an optimisation, not a requirement.
  }
}
