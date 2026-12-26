// Imported first, for its side effect: it synchronously applies the cached theme
// class to <html> before React renders, so the window never flashes the wrong
// palette on launch (the authoritative core value is reconciled in by the theme
// store once its IPC read resolves).
import './theme/theme-boot';

import React from 'react';
import ReactDOM from 'react-dom/client';

import App from './App';
import { commands } from './bindings';
import { isErr } from './lib/ipc';
import { loadCatalog } from './lib/locale-catalog';
import { useLocaleStore } from './stores/locale-store';
import './styles.css';

// The menu of the right mouse button that the webview brings along belongs to a browser:
// it reloads the page and goes back. It is good for text, though, so it stays where some
// is selected or typed. Rows have a menu of their own.
//
// In development it stays everywhere, for the inspector.
if (!import.meta.env.DEV) {
  window.addEventListener('contextmenu', (event) => {
    const typed =
      event.target instanceof Element && event.target.closest('input, textarea') !== null;
    const selected = window.getSelection()?.isCollapsed === false;
    if (!typed && !selected) event.preventDefault();
  });
}

// How long to wait for the core to report the resolved locale before rendering
// anyway. Catalogs are local JSON (a sub-frame import), so the only variable is
// the IPC round-trip; if the bridge is cold or hung this bound keeps launch from
// stalling and the app opens in English, which the store then reconciles.
const LOCALE_BOOT_TIMEOUT_MS = 1500;

// Resolve the persisted locale and seed the store BEFORE the first render, so
// App's single `IntlProvider` paints in the correct language from frame one. This
// is a named async function (not top-level await) to avoid WebView module-graph
// quirks with top-level await. Any failure — IPC error, timeout, or a non-Tauri
// context with no bridge — leaves the store on its statically-bundled English
// default, so the app always mounts.
async function seedLocale(): Promise<void> {
  try {
    const timeout = new Promise<'timeout'>((resolve) =>
      setTimeout(() => resolve('timeout'), LOCALE_BOOT_TIMEOUT_MS),
    );
    const settled = await Promise.race([commands.getLocale(), timeout]);
    if (settled === 'timeout' || isErr(settled)) {
      return;
    }
    const { preference, resolved } = settled.data;
    const messages = await loadCatalog(resolved);
    useLocaleStore.setState({ preference, resolved, messages, hydrated: true });
  } catch {
    // Fall through to the English default already in the store.
  }
}

async function bootstrap(): Promise<void> {
  await seedLocale();
  ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
  // First paint is done — from the boot seed above, or the English default if that
  // seed hit its timeout / errored. Now kick off the store's post-mount reconcile:
  // it re-reads the persisted locale WITHOUT a timeout and applies it when it
  // differs from what is showing, so a slow bridge that resolved only AFTER the
  // first-paint timeout still lands the user's real language instead of stranding
  // the app in English. The reconcile drops its result if the user has since picked
  // a language, so it can never override a live choice.
  void useLocaleStore.getState().initialize();
}

void bootstrap();
