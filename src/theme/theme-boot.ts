// Synchronous first-paint theme bootstrap. Imported FIRST in main.tsx, before
// `ReactDOM.createRoot(...).render(...)`, so it runs before the first paint and
// the window opens in the correct palette instead of flashing the default.
//
// It reads the cached preference (mirrored from the core on every change) and
// applies the matching `.light`/`.dark` class to <html> — or neither for
// 'system', letting the stylesheet's `@media (prefers-color-scheme: dark)
// :root:not(.light)` rule resolve the OS palette. The store later reconciles
// against the authoritative core value.
//
// This is a bundled ES module imported by main.tsx, NOT an inline <script>, so
// it satisfies the renderer CSP `script-src 'self'` (an inline theme script
// would be blocked).

import { applyThemeClasses } from './theme-logic';
import { readCachedTheme } from './theme-cache';

const cached = readCachedTheme();

// No cache (first launch, or storage unavailable): leave the class list as the
// document ships it. 'system' resolves through CSS, and the store applies the
// authoritative value the moment the core read resolves.
if (cached !== null && typeof document !== 'undefined') {
  applyThemeClasses(document.documentElement.classList, cached);
}
