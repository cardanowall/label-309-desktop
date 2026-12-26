// Pure theme-resolution logic, kept apart from the store and the DOM so it can
// be unit-tested without jsdom.
//
// Strategy (mirrors how the token CSS is authored):
//   - 'dark'   → force the `.dark` class on <html>.
//   - 'light'  → force the `.light` class on <html>.
//   - 'system' → remove BOTH classes and let the stylesheet resolve it. The
//                light tokens are the `:root` default, and a
//                `@media (prefers-color-scheme: dark) :root:not(.light)` rule
//                swaps in the dark tokens when the OS prefers dark. No JS media
//                listener is required for the colours to track the OS — the CSS
//                already does — so 'system' is simply "no explicit class".
//
// This keeps the renderer free of any inline theme <script>, which the CSP
// (`script-src 'self'`) requires.

import type { Theme } from '../bindings';

export const HTML_THEME_CLASSES = ['light', 'dark'] as const;
export type HtmlThemeClass = (typeof HTML_THEME_CLASSES)[number];

// The class to add to <html> for a given preference, or null when no explicit
// class should be present (the 'system' case, resolved by CSS).
export function htmlClassForTheme(theme: Theme): HtmlThemeClass | null {
  switch (theme) {
    case 'dark':
      return 'dark';
    case 'light':
      return 'light';
    case 'system':
      return null;
  }
}

// The concrete light/dark palette a preference resolves to right now, given the
// current OS dark-mode preference. Used where the UI needs the *effective*
// appearance (not the stored preference) — e.g. to pick an asset variant.
export function resolveAppearance(theme: Theme, systemPrefersDark: boolean): HtmlThemeClass {
  if (theme === 'system') {
    return systemPrefersDark ? 'dark' : 'light';
  }
  return theme;
}

// Apply the preference to a class list (the <html> element's). Centralised so
// the store and any first-paint bootstrap mutate the DOM the exact same way:
// remove every theme class, then add the one the preference calls for (none for
// 'system').
export function applyThemeClasses(classList: DOMTokenList, theme: Theme): void {
  const target = htmlClassForTheme(theme);
  for (const cls of HTML_THEME_CLASSES) {
    if (cls === target) {
      classList.add(cls);
    } else {
      classList.remove(cls);
    }
  }
}
