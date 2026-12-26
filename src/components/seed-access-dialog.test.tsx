// @vitest-environment jsdom

// The seed reveal gate binds re-authentication to the vault's actual protector
// mode, read from the authenticated lock projection (`mode`):
//
//   • keychain-only vault: no passphrase field, the
//     actions are usable immediately (the core's native confirm is the gate), and
//     the command is invoked with a null passphrase.
//   • passphrase-backed vault: a passphrase field, the
//     actions gated until one is typed, and the typed value is forwarded.
//
// Assertions are on testids / command invocations — never on copy.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { SeedAccessDialog } from './seed-access-dialog';
import { useLockStore } from '../stores/lock-store';
import { renderWithIntl as render } from '../test-support/intl';

const IDENTITY_ID = '11111111-1111-1111-1111-111111111111';
const SEED = 'L309-SEED-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ';

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue({ seed: SEED });
});

afterEach(cleanup);

describe('SeedAccessDialog re-auth mode', () => {
  it('a keychain-only vault reveals with no passphrase field and forwards a null passphrase', async () => {
    useLockStore.setState({ unlocked: true, mode: 'keychain' });
    render(<SeedAccessDialog identityId={IDENTITY_ID} open onOpenChange={vi.fn()} />);

    await screen.findByTestId('seed-access-gate');
    // No passphrase input for a keychain-only vault — the reported bug was this
    // path demanding a passphrase the vault never had.
    expect(screen.queryByTestId('seed-access-passphrase')).toBeNull();

    const reveal = screen.getByTestId('seed-access-reveal');
    // Usable immediately: there is no passphrase to type, so nothing gates it.
    expect(reveal.hasAttribute('disabled')).toBe(false);

    fireEvent.click(reveal);

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('reveal_seed', {
        identityId: IDENTITY_ID,
        passphrase: null,
      });
    });
    // The transient reveal view takes over on success.
    await screen.findByTestId('seed-revealed');
  });

  it('has the seed on the page only while it is held, and has the core copy it', async () => {
    invokeMock.mockImplementation((cmd: string) =>
      Promise.resolve(cmd === 'reveal_seed' ? { seed: SEED } : null),
    );
    useLockStore.setState({ unlocked: true, mode: 'keychain' });
    render(<SeedAccessDialog identityId={IDENTITY_ID} open onOpenChange={vi.fn()} />);
    fireEvent.click(screen.getByTestId('seed-access-reveal'));
    const box = await screen.findByTestId('seed-hold-to-reveal');
    const isOnThePage = (): boolean => document.body.innerHTML.includes(SEED);
    // The seed is not among what is copied with the text around it unless it is there.
    const copyAll = (): boolean => {
      document.getSelection()?.selectAllChildren(screen.getByTestId('seed-revealed'));
      return fireEvent.copy(box);
    };
    expect([isOnThePage(), copyAll()]).toEqual([false, true]);
    fireEvent.pointerDown(box);
    expect([isOnThePage(), copyAll()]).toEqual([true, false]);
    fireEvent.pointerUp(box);
    expect([isOnThePage(), copyAll()]).toEqual([false, true]);
    fireEvent.click(screen.getByTestId('seed-copy'));
    const copied = invokeMock.mock.calls.filter(([cmd]) => cmd === 'copy_seed');
    expect(copied.map(([, args]) => args)).toEqual(Array(2).fill({ seed: SEED }));
  });

  it('a passphrase-backed vault gates on the typed passphrase and forwards it', async () => {
    useLockStore.setState({ unlocked: true, mode: 'passphrase' });
    render(<SeedAccessDialog identityId={IDENTITY_ID} open onOpenChange={vi.fn()} />);

    await screen.findByTestId('seed-access-gate');
    const input = screen.getByTestId('seed-access-passphrase');
    const reveal = screen.getByTestId('seed-access-reveal');
    // Gated until a passphrase is entered.
    expect(reveal.hasAttribute('disabled')).toBe(true);

    fireEvent.change(input, { target: { value: 'open sesame' } });
    expect(reveal.hasAttribute('disabled')).toBe(false);

    fireEvent.submit(screen.getByTestId('seed-access-gate'));

    await waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith('reveal_seed', {
        identityId: IDENTITY_ID,
        passphrase: 'open sesame',
      });
    });
  });

  it('wipes the typed passphrase even when the command rejects at the transport', async () => {
    // A real Error (transport/runtime rejection) is rethrown by the typed wrapper,
    // not returned as a structured result — the dialog must still clear the secret.
    invokeMock.mockRejectedValue(new Error('transport down'));
    useLockStore.setState({ unlocked: true, mode: 'passphrase' });
    render(<SeedAccessDialog identityId={IDENTITY_ID} open onOpenChange={vi.fn()} />);

    await screen.findByTestId('seed-access-gate');
    const input = screen.getByTestId('seed-access-passphrase') as HTMLInputElement;
    fireEvent.change(input, { target: { value: 'super secret' } });
    fireEvent.submit(screen.getByTestId('seed-access-gate'));

    // The passphrase is wiped from state on the rejection path, and a generic error
    // surfaces rather than an unhandled promise.
    await waitFor(() => expect(screen.getByRole('alert')).not.toBeNull());
    expect(input.value).toBe('');
  });
});
