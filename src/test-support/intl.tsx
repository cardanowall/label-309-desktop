// Test IntlProvider wrapper. Components that call `useTranslations` require an
// `IntlProvider` above them; in the running app that provider lives in `App.tsx`,
// but component tests render subtrees directly, so they wrap with this instead.
//
// It always renders against the static English catalog — the canonical key
// inventory — so tests exercise the real messages without a locale round-trip.
// `onError` is a no-op so a missing key surfaces as the fallback key path (which a
// test can assert on) rather than noisy `console.error` output.

import { render, type RenderOptions, type RenderResult } from '@testing-library/react';
import { type ReactElement, type ReactNode } from 'react';
import { IntlProvider } from 'use-intl';

import enCatalog from '../messages/en.json';

export function TestIntlProvider({ children }: { children: ReactNode }): ReactElement {
  return (
    <IntlProvider locale="en" messages={enCatalog} onError={() => {}}>
      {children}
    </IntlProvider>
  );
}

// Render `ui` wrapped in the English `IntlProvider`. Extra render options pass
// through; a test that needs another provider (e.g. a QueryClient) nests it inside
// the passed `ui`.
export function renderWithIntl(
  ui: ReactElement,
  options?: Omit<RenderOptions, 'wrapper'>,
): RenderResult {
  return render(ui, { wrapper: TestIntlProvider, ...options });
}
