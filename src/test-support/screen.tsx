// A screen as it is in the window: with its messages, the readings it shares with the
// others, the signals of the core, and the short messages over it.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, screen, type RenderResult } from '@testing-library/react';
import { useEffect, type ReactElement } from 'react';

import './jsdom-polyfills';

import { renderWithIntl } from './intl';
import { Toaster } from '../components/toaster';
import { UnlockDialog } from '../components/unlock-dialog';
import { useChangesStore } from '../stores/changes-store';
import { useToastStore } from '../stores/toast-store';
import { useUnlockStore } from '../stores/unlock-store';

function Window({ children }: { readonly children: ReactElement }): ReactElement {
  useEffect(() => useChangesStore.getState().follow(), []);
  return (
    <>
      {children}
      <UnlockDialog />
      <Toaster />
    </>
  );
}

export function openScreen(ui: ReactElement): RenderResult {
  useToastStore.setState({ toasts: [] });
  useUnlockStore.setState({ isOpen: false });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <Window>{ui}</Window>
    </QueryClientProvider>,
  );
}

// Open the menu behind the three dots and choose the action `id` in it.
export function chooseMore(id: string): void {
  openMore();
  fireEvent.click(screen.getByTestId(`action-${id}`));
}

export function openMore(): void {
  fireEvent.keyDown(screen.getByTestId('more-actions'), { key: 'Enter' });
}

// The ids of what the row offers in the menu of the right mouse button.
export function menuOf(row: HTMLElement): string[] {
  fireEvent.contextMenu(row);
  return screen
    .getAllByRole('menuitem')
    .map((item) => (item.dataset['testid'] ?? '').replace('menu-', ''));
}

// The rows of the list, by their test ids.
export function rowIds(): (string | undefined)[] {
  return screen.queryAllByRole('option').map((row) => row.dataset['testid']);
}

export function typeInto(testId: string, value: string): void {
  fireEvent.change(screen.getByTestId(testId), { target: { value } });
}
