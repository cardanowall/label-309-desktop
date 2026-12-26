// @vitest-environment jsdom

// The import-from-seed dialog's outcome semantics. The load-bearing contract:
// a declined native confirmation is the user's own cancel and surfaces as a
// neutral status (the typed seed was wiped, so the emptied form must be
// explained), while a real failure keeps the destructive error channel. The
// two channels are mutually exclusive.
//
// A vault file replaced under the open session is told apart from a failure worth
// retrying, on every surface that changes the vault.
//
// Assertions are on roles / testids / command calls, never on copy; where two
// failures must read differently, the two texts are compared with each other.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { type ReactElement } from 'react';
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

import type { IdentityProjection, IpcErrorCode } from '../bindings';
import { IdentityActions, useIdentityActions } from './identity-actions';
import { renderWithIntl as render } from '../test-support/intl';
import { openScreen } from '../test-support/screen';

const SEED = 'L309-SEED-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ';

// Open the import dialog and submit a label + seed against the mocked command.
async function submitImport(): Promise<void> {
  render(<IdentityActions onChanged={vi.fn()} />);
  fireEvent.click(screen.getByTestId('identity-import'));
  await screen.findByTestId('identity-import-form');
  fireEvent.change(screen.getByTestId('identity-import-label-input'), {
    target: { value: 'Work' },
  });
  fireEvent.change(screen.getByTestId('identity-import-seed-input'), {
    target: { value: SEED },
  });
  fireEvent.submit(screen.getByTestId('identity-import-form'));
}

beforeEach(() => {
  invokeMock.mockReset();
});

afterEach(cleanup);

describe('ImportDialog outcome semantics', () => {
  it('acknowledges a declined native confirm as a neutral status, not an error', async () => {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === 'import_identity'
        ? Promise.reject({ code: 'confirmation-denied', message: 'x' })
        : Promise.resolve(null),
    );

    await submitImport();

    const note = await screen.findByTestId('identity-import-note');
    expect(note.getAttribute('role')).toBe('status');
    // The destructive error channel stays empty for a user cancel, and the
    // dialog stays open for a retry.
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.getByTestId('identity-import-form')).not.toBeNull();
  });

  it('has the page copy nothing with the typed seed in it', async () => {
    invokeMock.mockResolvedValue(null);
    render(<IdentityActions onChanged={vi.fn()} />);
    fireEvent.click(screen.getByTestId('identity-import'));
    const seed = await screen.findByTestId('identity-import-seed-input');
    const label = screen.getByTestId('identity-import-label-input');
    fireEvent.change(seed, { target: { value: SEED } });
    // False is what the page has no say in any more.
    expect([fireEvent.copy(seed), fireEvent.cut(seed)]).toEqual([false, false]);
    expect([fireEvent.copy(label), fireEvent.cut(label)]).toEqual([true, true]);
    // Everything there is, as with Cmd+A outside of a field.
    document.getSelection()?.selectAllChildren(screen.getByTestId('identity-import-form'));
    expect(fireEvent.copy(screen.getByTestId('identity-import-form'))).toBe(false);
  });

  it('keeps the destructive error channel for a real failure', async () => {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === 'import_identity'
        ? Promise.reject({ code: 'internal', message: 'x' })
        : Promise.resolve(null),
    );

    await submitImport();

    await waitFor(() => {
      expect(screen.getByRole('alert')).not.toBeNull();
    });
    expect(screen.queryByTestId('identity-import-note')).toBeNull();
  });
});

describe('A vault that changed on disk', () => {
  const IDENTITY: IdentityProjection = {
    identity_id: 'id-1',
    ed25519_pub: '3d'.repeat(32),
    x25519_pub: 'aa'.repeat(32),
    xwing_pub: 'bb'.repeat(1216),
    fingerprint: '3d'.repeat(32),
    age_recipient: 'age1classicalexample',
    age1pqc_recipient: 'age1pqc1pqcexample',
    archived: false,
    created_at: '2026-01-01T00:00:00Z',
  };

  // What a surface says when its command fails with `code`.
  async function alertAfter(
    code: IpcErrorCode,
    command: string,
    act: () => Promise<void>,
  ): Promise<string> {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === command ? Promise.reject({ code, message: 'x' }) : Promise.resolve(null),
    );
    await act();
    const text = await failureText();
    cleanup();
    return text;
  }

  const importing = submitImport;

  // What a screen offers for an identity, as buttons.
  function Actions({ onChanged }: { readonly onChanged: () => void }): ReactElement {
    const { actionsOf, dialogs } = useIdentityActions(onChanged);
    return (
      <>
        {actionsOf(IDENTITY, 'Work').map(({ id, run }) => (
          <button key={id} type="button" data-testid={id} onClick={run} />
        ))}
        {dialogs}
      </>
    );
  }

  const renaming = async (): Promise<void> => {
    openScreen(<Actions onChanged={vi.fn()} />);
    fireEvent.click(screen.getByTestId('rename'));
    fireEvent.submit(await screen.findByTestId('identity-label-form'));
  };

  const archiving = async (): Promise<void> => {
    openScreen(<Actions onChanged={vi.fn()} />);
    fireEvent.click(screen.getByTestId('archive'));
  };

  // A dialog says it in its place. Over a screen it is a message.
  const failureText = async (): Promise<string> => {
    const said = await waitFor(() => {
      const found = screen.queryByRole('alert') ?? screen.queryByTestId('toast');
      expect(found).not.toBeNull();
      return found!;
    });
    return said.textContent ?? '';
  };

  it.each([
    ['import', 'import_identity', importing],
    ['rename', 'rename_identity', renaming],
    ['archive', 'archive_identity', archiving],
  ] as const)('is not reported as a failure worth retrying: %s', async (_, command, act) => {
    const changed = await alertAfter('vault-changed-on-disk', command, act);
    const other = await alertAfter('internal', command, act);
    expect(changed).not.toBe('');
    expect(changed).not.toBe(other);
  });

  it('says nothing of an archive that the user has declined', async () => {
    const onChanged = vi.fn();
    invokeMock.mockRejectedValue({ code: 'confirmation-denied', message: 'x' });
    openScreen(<Actions onChanged={onChanged} />);
    fireEvent.click(screen.getByTestId('archive'));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('archive_identity', expect.anything()),
    );
    await new Promise((resolve) => setTimeout(resolve));
    expect(screen.queryByTestId('toast')).toBeNull();
    expect(onChanged).not.toHaveBeenCalled();
  });
});
