// @vitest-environment jsdom

import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { SETTINGS_SECTIONS } from '../routes';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { playCore } from '../test-support/core';
import { openScreen } from '../test-support/screen';
import { SettingsView } from './settings-view';

const shown = () => screen.getByTestId('settings-content').dataset['section'];
const current = () =>
  screen
    .getAllByRole('button')
    .filter((button) => button.getAttribute('aria-current') === 'page')
    .map((button) => button.dataset['testid']);

afterEach(cleanup);

it('shows the part that is chosen, and the one that another screen sends the user to', () => {
  playCore({ app_version: () => '9.9.9' });
  useProviderStore.setState({ ...useProviderStore.getInitialState(), hydrated: true }, true);
  useRouteStore.setState(useRouteStore.getInitialState(), true);
  openScreen(<SettingsView />);
  for (const section of SETTINGS_SECTIONS) {
    fireEvent.click(screen.getByTestId(`settings-section-${section}`));
    expect(shown()).toBe(section);
    expect(current()).toEqual([`settings-section-${section}`]);
  }
  act(() => useRouteStore.getState().openSettings('gateways'));
  expect(shown()).toBe('gateways');
});

it('goes on at the name of a part that was gone to from elsewhere, and not from its list', async () => {
  playCore({ app_version: () => '9.9.9' });
  useProviderStore.setState({ ...useProviderStore.getInitialState(), hydrated: true }, true);
  useRouteStore.setState({ ...useRouteStore.getInitialState(), route: 'settings' }, true);
  openScreen(<SettingsView />);
  act(() => useRouteStore.getState().openSettings('about'));
  expect(document.activeElement).toBe(screen.getByRole('heading', { level: 2 }));
  const choice = screen.getByTestId('settings-section-data');
  choice.focus();
  fireEvent.click(choice);
  expect(document.activeElement).toBe(choice);
});
