// @vitest-environment jsdom

// What is still missing before a record can be published leads to where it is put in order.

import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import type { IpcErrorCode } from '../../bindings';
import { DEFAULT_ROUTE } from '../../routes';
import type { BlockReason as Reason } from '../../stores/compose-store';
import { useLockStore } from '../../stores/lock-store';
import { useRouteStore } from '../../stores/route-store';
import { useUnlockStore } from '../../stores/unlock-store';
import { playCore } from '../../test-support/core';
import { renderWithIntl } from '../../test-support/intl';
import { lockedVault } from '../../test-support/lock-status';
import { BlockReason } from './block-reason';
import { UnlockDialog } from '../unlock-dialog';

const onAskAgain = vi.fn();
const show = (reason: Reason) =>
  renderWithIntl(
    <>
      <BlockReason reason={reason} onAskAgain={onAskAgain} />
      <UnlockDialog />
    </>,
  );
const press = (way: string) => fireEvent.click(screen.getByTestId(`compose-block-${way}`));
const buttons = () => screen.queryAllByRole('button').map(({ dataset }) => dataset['testid']);

beforeEach(() => {
  playCore({ vault_status: () => lockedVault('passphrase') });
  onAskAgain.mockReset();
  useLockStore.setState({ unlocked: false, identityCount: 0, hydrated: true, vaultStatus: null });
  useRouteStore.setState({ route: DEFAULT_ROUTE });
  useUnlockStore.setState({ isOpen: false });
});

afterEach(cleanup);

describe('what is missing', () => {
  it('is an open vault: it is opened here', async () => {
    show({ code: 'needs-unlock' });
    expect(screen.queryByTestId('unlock-form')).toBeNull();
    press('unlock');
    await screen.findByTestId('unlock-form');
    expect(useRouteStore.getState().route).toBe(DEFAULT_ROUTE);
  });

  it.each([
    [{ code: 'needs-identity' }, 'identities'],
    [{ code: 'needs-provider' }, 'settings'],
    [{ code: 'no-price', quoteError: 'key-rejected' }, 'settings'],
  ] as const)('is put in order on another screen: %o', (reason, route) => {
    show(reason);
    press(route);
    expect(useRouteStore.getState().route).toBe(route);
  });

  it.each([
    { code: 'needs-contacts' },
    { code: 'needs-funds' },
    { code: 'no-price', quoteError: 'key-rejected' },
    { code: 'no-price', quoteError: 'internal' },
    { code: 'no-price' },
  ] as const)('may be in order by now, which only asking again tells: %o', (reason) => {
    show(reason);
    press('again');
    expect(onAskAgain).toHaveBeenCalledOnce();
  });

  it('is a price, and why there is none', () => {
    const textFor = (quoteError: IpcErrorCode): string | null => {
      cleanup();
      show({ code: 'no-price', quoteError });
      return screen.getByTestId('compose-block-reason').textContent;
    };
    const texts = (['mixed-kem', 'file-changed', 'internal', 'key-rejected'] as const).map(textFor);
    expect(new Set(texts).size).toBe(texts.length);
  });

  it('is in the form itself, where no button leads', () => {
    show({ code: 'needs-content' });
    expect(screen.queryByTestId('compose-block-reason')).not.toBeNull();
    expect(buttons()).toEqual([]);
  });
});
