// @vitest-environment jsdom

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import { useThemeStore } from '../../stores/theme-store';
import { answer, callsOf, deferred, playCore } from '../../test-support/core';
import { openScreen } from '../../test-support/screen';
import { GeneralSettings } from './general';

const refused = () => {
  throw { code: 'internal', message: 'x' };
};
const chosen = (id: string) => screen.getByTestId(id).getAttribute('data-state');
const choose = async (control: string, option: string): Promise<void> => {
  fireEvent.keyDown(await screen.findByTestId(control), { key: 'Enter' });
  fireEvent.keyDown(await screen.findByTestId(option), { key: 'Enter' });
};
const tier = async () =>
  (await screen.findByTestId('settings-notifications-control')).dataset['value'];

beforeEach(() => {
  playCore({ get_notification_tier: () => 'generic' });
  useThemeStore.setState({ theme: 'light', hydrated: true });
});

afterEach(cleanup);

describe('the theme', () => {
  it('is shown as chosen only once it is known', () => {
    useThemeStore.setState({ hydrated: false });
    openScreen(<GeneralSettings />);
    expect(chosen('settings-theme-light')).toBe('unchecked');
  });

  it('changes at once and is kept', async () => {
    openScreen(<GeneralSettings />);
    fireEvent.click(screen.getByTestId('settings-theme-dark'));
    await waitFor(() => expect(chosen('settings-theme-dark')).toBe('checked'));
    expect(callsOf('set_theme')).toEqual([{ theme: 'dark' }]);
  });

  it('says so when it could not be kept', async () => {
    openScreen(<GeneralSettings />);
    answer({ set_theme: refused });
    fireEvent.click(screen.getByTestId('settings-theme-dark'));
    expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
  });
});

describe('the notifications', () => {
  it('say as much as was chosen', async () => {
    openScreen(<GeneralSettings />);
    expect(await tier()).toBe('generic');
    await choose('settings-notifications-control', 'settings-notifications-off');
    await waitFor(async () => expect(await tier()).toBe('off'));
    expect(callsOf('set_notification_tier')).toEqual([{ tier: 'off' }]);
    expect(screen.queryByTestId('toast')).toBeNull();
  });

  it('are shown as they are when the choice could not be kept', async () => {
    openScreen(<GeneralSettings />);
    await tier();
    answer({ set_notification_tier: refused });
    await choose('settings-notifications-control', 'settings-notifications-detailed');
    expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
    await waitFor(async () => expect(await tier()).toBe('generic'));
  });

  it('stay as they were chosen last, also when an earlier choice could not be kept', async () => {
    openScreen(<GeneralSettings />);
    await tier();
    const first = deferred<unknown>();
    const second = deferred<unknown>();
    const answers = [first, second];
    answer({ set_notification_tier: () => answers.shift()!.promise });
    await choose('settings-notifications-control', 'settings-notifications-detailed');
    await choose('settings-notifications-control', 'settings-notifications-off');
    first.reject({ code: 'internal', message: 'x' });
    await screen.findByTestId('toast');
    await new Promise((resolve) => setTimeout(resolve));
    expect(await tier()).toBe('off');
    answer({ get_notification_tier: () => 'off' });
    second.resolve(null);
    await waitFor(() => expect(callsOf('set_notification_tier')).toHaveLength(2));
    expect(await tier()).toBe('off');
  });
});
