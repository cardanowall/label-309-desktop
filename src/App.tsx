import { useEffect, type ReactElement } from 'react';
import { IntlProvider } from 'use-intl';

import { AppShell } from './components/app-shell';
import { RenderGuard } from './components/render-guard';
import { StartupGate } from './components/startup-gate';
import { AppQueryClientProvider } from './query/query-client';
import { useLocaleStore } from './stores/locale-store';

// Application root. The single `IntlProvider` in the whole app lives here, reading
// the active locale and catalog from the locale store: boot seeds the store before
// first render, and every live language switch replaces `messages`, so the entire
// tree re-renders in the new language with no reload and no second provider. Inside
// it, the startup gate shows the recovery screen instead of the app when the core
// could not open the app's data. Past the gate, the TanStack Query provider wraps
// the shell so command-backed reads share one client, and the shell owns the
// sidebar + content frame and the lock/theme bootstrap.
export default function App(): ReactElement {
  const resolved = useLocaleStore((s) => s.resolved);
  const messages = useLocaleStore((s) => s.messages);

  // Screen readers pick the voice, and the webview the hyphenation, by this.
  useEffect(() => {
    document.documentElement.lang = resolved;
  }, [resolved]);

  return (
    <IntlProvider
      locale={resolved}
      messages={messages}
      // In development, leave `onError` at use-intl's default so unresolved keys and
      // malformed ICU surface loudly. In a shipped build, replace it with a no-op so
      // a single missing string never spams the user's console. The fallback (the
      // key path) still renders in place either way.
      onError={import.meta.env.DEV ? undefined : () => {}}
    >
      <RenderGuard isWholeWindow>
        <StartupGate>
          <AppQueryClientProvider>
            <AppShell />
          </AppQueryClientProvider>
        </StartupGate>
      </RenderGuard>
    </IntlProvider>
  );
}
