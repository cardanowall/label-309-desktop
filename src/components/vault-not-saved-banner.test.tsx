// @vitest-environment jsdom

// The strip about a change of the vault that the disk has not confirmed.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { useLockStore } from '../stores/lock-store';
import { answer, playCore } from '../test-support/core';
import { renderWithIntl as render } from '../test-support/intl';
import { lockedAfter, openStatus } from '../test-support/lock-status';
import { VaultNotSavedBanner } from './vault-not-saved-banner';

const strip = () => screen.queryByTestId('vault-not-saved-banner');
const button = () => screen.getByTestId<HTMLButtonElement>('vault-not-saved-banner-cta');
const { applyStatus } = useLockStore.getState();

beforeEach(() => {
  playCore();
  useLockStore.setState(useLockStore.getInitialState(), true);
  applyStatus(openStatus('both', { is_lasting: false }));
  render(<VaultNotSavedBanner />);
});
afterEach(cleanup);

it('stays until the disk has confirmed the change', async () => {
  const told = strip()?.textContent;
  answer({ settle_vault: () => openStatus('both', { changes: 2, is_lasting: false }) });
  fireEvent.click(button());
  await waitFor(() => expect(useLockStore.getState().changes).toBe(2));
  await waitFor(() => expect(button().disabled).toBe(false));
  expect(strip()?.textContent).toBe(told);

  answer({ settle_vault: () => openStatus('both', { changes: 3 }) });
  fireEvent.click(button());
  await waitFor(() => expect(strip()).toBeNull());
});

it('says why another attempt came to nothing', async () => {
  const told = strip()?.textContent;
  answer({
    settle_vault: () => {
      throw { code: 'vault-changed-on-disk', message: 'x' };
    },
  });
  fireEvent.click(button());
  await waitFor(() => expect(strip()?.textContent).not.toBe(told));
  expect(button().disabled).toBe(false);
});

it('goes away with a lock, after which the file is what counts', () => {
  act(() => applyStatus(lockedAfter(useLockStore.getState())));
  expect(strip()).toBeNull();
});
