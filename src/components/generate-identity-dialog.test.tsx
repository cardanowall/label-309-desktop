// @vitest-environment jsdom

// The generate-identity ceremony. The load-bearing contract is the command flow
// and the gating, not copy:
//   • opening previews a candidate (avatar renders from its projection);
//   • Regenerate previews again (a fresh candidate);
//   • Continue reveals the candidate seed for backup;
//   • Save is disabled until the "I saved it" checkbox is ticked, then commits the
//     candidate by token + label and signals the parent via onChanged;
//   • a `no-vault` from commit (candidate revoked) routes to the restart state.
//
// Assertions are on command calls + phase data-* + disabled state — never copy.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { type ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { CandidateProjection } from '../bindings';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { GenerateIdentityDialog } from './generate-identity-dialog';
import { renderWithIntl as render } from '../test-support/intl';

const PROJECTION: CandidateProjection = {
  ed25519_pub: '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
  x25519_pub: 'aa'.repeat(32),
  xwing_pub: 'bb'.repeat(1216),
  fingerprint: '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
  age_recipient: 'age1classicalexample',
  age1pqc_recipient: 'age1pqc1pqcexample',
};

const SEED_BECH32 = 'l309-seed-1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq';

// Build an invoke implementation from a command→handler map; a thrown value is
// rejected (the IPC layer maps it to an error result). Unmapped → null.
function mockCommands(handlers: Record<string, (args: unknown) => unknown>): void {
  invokeMock.mockImplementation((cmd: string, args?: unknown) => {
    if (cmd in handlers) {
      try {
        return Promise.resolve(handlers[cmd]!(args));
      } catch (e) {
        return Promise.reject(e);
      }
    }
    return Promise.resolve(null);
  });
}

function renderDialog(onChanged = vi.fn(), onOpenChange = vi.fn()): ReactElement {
  return <GenerateIdentityDialog open onOpenChange={onOpenChange} onChanged={onChanged} />;
}

const discarded = (): unknown[] =>
  invokeMock.mock.calls
    .filter((c) => c[0] === 'discard_candidate_identity')
    .map((c) => (c[1] as { candidateToken: string }).candidateToken);

beforeEach(() => {
  invokeMock.mockReset();
});

afterEach(cleanup);

describe('GenerateIdentityDialog', () => {
  it('previews a candidate on open and renders its avatar + fingerprint', async () => {
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
    });

    render(renderDialog());

    // The preview phase renders with the candidate's fingerprint short form.
    await screen.findByTestId('generate-preview');
    expect(screen.getByTestId('generate-fingerprint').textContent).toBe(
      PROJECTION.fingerprint.slice(0, 16),
    );
    // The avatar mosaic renders (role=img).
    expect(screen.getAllByRole('img').length).toBeGreaterThan(0);
  });

  it('Regenerate previews a fresh candidate', async () => {
    let previews = 0;
    mockCommands({
      preview_candidate_identity: () => {
        previews += 1;
        return { candidate_token: `tok-${previews}`, projection: PROJECTION };
      },
    });

    render(renderDialog());
    await screen.findByTestId('generate-preview');
    expect(previews).toBe(1);

    fireEvent.click(screen.getByTestId('generate-regenerate'));

    // A second preview was requested (a new candidate token minted core-side).
    await waitFor(() => expect(previews).toBe(2));
  });

  it('commits the very candidate whose seed was shown when two previews overlap', async () => {
    // StrictMode asks for two previews; the answer to the second one is late.
    let previews = 0;
    let answerSecond = (): void => {};
    const candidate = (n: number): unknown => ({
      candidate_token: `tok-${n}`,
      projection: PROJECTION,
    });
    mockCommands({
      preview_candidate_identity: () => {
        previews += 1;
        if (previews === 1) return candidate(1);
        return new Promise((resolve) => {
          answerSecond = () => resolve(candidate(2));
        });
      },
      reveal_candidate_seed: (args) => ({
        seed: `seed of ${(args as { candidateToken: string }).candidateToken}`,
      }),
    });

    render(renderDialog(), { reactStrictMode: true });
    await waitFor(() => expect(previews).toBe(2));
    await act(async () => {
      await Promise.resolve();
    });
    expect(screen.queryByTestId('generate-continue')).toBeNull();

    answerSecond();
    fireEvent.click(await screen.findByTestId('generate-continue'));
    expect((await screen.findByTestId('generate-seed')).textContent).toBe('seed of tok-2');
    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    fireEvent.click(screen.getByTestId('generate-save-submit'));
    await waitFor(() => {
      const call = invokeMock.mock.calls.find((c) => c[0] === 'commit_candidate_identity');
      expect(call?.[1]).toMatchObject({ candidateToken: 'tok-2' });
    });
    // Nobody will ever see the first one.
    expect(discarded()).toContain('tok-1');
  });

  it('has the core forget the candidates that become no identity', async () => {
    let previews = 0;
    const answers: Array<() => void> = [];
    mockCommands({
      preview_candidate_identity: () => {
        const candidate = { candidate_token: `tok-${(previews += 1)}`, projection: PROJECTION };
        return new Promise((resolve) => answers.push(() => resolve(candidate)));
      },
    });
    const { unmount } = render(renderDialog());
    answers[0]!();
    fireEvent.click(await screen.findByTestId('generate-regenerate'));
    expect(discarded()).toEqual([]);
    await act(async () => answers[1]!());
    expect(discarded()).toEqual(['tok-1']);

    // The third is on its way when the dialog closes.
    fireEvent.click(screen.getByTestId('generate-regenerate'));
    unmount();
    expect(discarded()).toEqual(['tok-1', 'tok-2']);
    await act(async () => answers[2]!());
    expect(discarded()).toEqual(['tok-1', 'tok-2', 'tok-3']);
  });

  it('has the core copy the seed, with the button and with the keyboard', async () => {
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      copy_seed: () => null,
    });
    render(renderDialog());
    fireEvent.click(await screen.findByTestId('generate-continue'));
    fireEvent.click(await screen.findByTestId('generate-copy'));
    // The page itself would have it kept in every history of the clipboard.
    const copyAround = (testId: string): boolean => {
      const selected = document.createRange();
      selected.selectNodeContents(screen.getByTestId(testId));
      document.getSelection()?.removeAllRanges();
      document.getSelection()?.addRange(selected);
      return fireEvent.copy(selected.startContainer);
    };
    expect(copyAround('generate-seed')).toBe(false);
    // Everything there is, as with Cmd+A.
    expect(copyAround('generate-save')).toBe(false);
    const copied = invokeMock.mock.calls.filter((c) => c[0] === 'copy_seed');
    expect(copied.map((c) => c[1])).toEqual(Array(3).fill({ seed: SEED_BECH32 }));
    // Anything else is copied as it is everywhere.
    expect(copyAround('generate-copy')).toBe(true);
  });

  it('Continue reveals the candidate seed and enters the save phase', async () => {
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
    });

    render(renderDialog());
    fireEvent.click(await screen.findByTestId('generate-continue'));

    // reveal_candidate_seed was called with the candidate token, and the save
    // phase now shows the revealed seed.
    await waitFor(() => {
      const call = invokeMock.mock.calls.find((c) => c[0] === 'reveal_candidate_seed');
      expect(call?.[1]).toEqual({ candidateToken: 'tok-1' });
    });
    await screen.findByTestId('generate-save');
    expect(screen.getByTestId('generate-seed').textContent).toBe(SEED_BECH32);
  });

  it('says that the seed is in a file only when the core has written one', async () => {
    let answer: () => unknown = () => ({ written: false, path_basename: '' });
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      export_candidate_seed_to_file: () => answer(),
    });
    render(renderDialog(vi.fn()));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    fireEvent.change(await screen.findByTestId('generate-label-input'), {
      target: { value: ' My key ' },
    });
    const calls = () =>
      invokeMock.mock.calls.filter(([command]) => command === 'export_candidate_seed_to_file');

    // The user closed the choice of a file.
    fireEvent.click(screen.getByTestId('generate-export'));
    await waitFor(() => expect(calls()).toHaveLength(1));
    expect(calls()[0]?.[1]).toEqual({ candidateToken: 'tok-1', label: 'My key' });
    expect(screen.queryByTestId('generate-exported')).toBeNull();

    answer = () => {
      throw { code: 'save-failed', message: 'x' };
    };
    fireEvent.click(screen.getByTestId('generate-export'));
    await screen.findByTestId('generate-export-failed');
    expect(screen.queryByTestId('generate-exported')).toBeNull();

    answer = () => ({ written: true, path_basename: 'mine.txt' });
    fireEvent.click(screen.getByTestId('generate-export'));
    expect((await screen.findByTestId('generate-exported')).textContent).toContain('mine.txt');
    expect(screen.queryByTestId('generate-export-failed')).toBeNull();
  });

  it('gates Save behind the saved-it checkbox, then commits by token + label', async () => {
    const onChanged = vi.fn();
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      commit_candidate_identity: () => ({
        identity_id: 'id-1',
        ed25519_pub: PROJECTION.ed25519_pub,
        x25519_pub: PROJECTION.x25519_pub,
        xwing_pub: PROJECTION.xwing_pub,
        fingerprint: PROJECTION.fingerprint,
        age_recipient: PROJECTION.age_recipient,
        age1pqc_recipient: PROJECTION.age1pqc_recipient,
        archived: false,
        created_at: '2026-01-01T00:00:00Z',
      }),
    });

    render(renderDialog(onChanged));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    await screen.findByTestId('generate-save');

    // Give the identity a label.
    fireEvent.change(screen.getByTestId('generate-label-input'), {
      target: { value: 'My key' },
    });

    // Save is disabled until the checkbox confirms the seed was saved.
    const save = screen.getByTestId('generate-save-submit') as HTMLButtonElement;
    expect(save.disabled).toBe(true);

    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    await waitFor(() => expect(save.disabled).toBe(false));

    fireEvent.click(save);

    // commit_candidate_identity was called with the token + trimmed label, and the
    // parent was signalled to re-fetch.
    await waitFor(() => {
      const call = invokeMock.mock.calls.find((c) => c[0] === 'commit_candidate_identity');
      expect(call?.[1]).toEqual({ candidateToken: 'tok-1', label: 'My key' });
    });
    await waitFor(() => expect(onChanged).toHaveBeenCalledTimes(1));
  });

  it('acknowledges a declined native confirm and keeps the ceremony alive', async () => {
    // The user declined the OS confirmation. That is their own cancel: the
    // ceremony must acknowledge it (a neutral status, not silence, not an
    // error) and stay in the save phase so Save can be pressed again.
    const onChanged = vi.fn();
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      commit_candidate_identity: () => {
        throw { code: 'confirmation-denied', message: 'x' };
      },
    });

    render(renderDialog(onChanged));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    await screen.findByTestId('generate-save');
    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    fireEvent.click(screen.getByTestId('generate-save-submit'));

    const note = await screen.findByTestId('generate-confirm-declined');
    expect(note.getAttribute('role')).toBe('status');
    // No phase change, no parent signal — the candidate is alive for a retry.
    expect(screen.queryByTestId('generate-expired')).toBeNull();
    expect(onChanged).not.toHaveBeenCalled();
    await waitFor(() => {
      expect((screen.getByTestId('generate-save-submit') as HTMLButtonElement).disabled).toBe(
        false,
      );
    });
  });

  it('lets a save end before the core forgets the candidate, when the dialog closes meanwhile', async () => {
    const onChanged = vi.fn();
    let isSaved = (): void => {};
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      commit_candidate_identity: () => new Promise<void>((resolve) => (isSaved = resolve)),
    });
    const { unmount } = render(renderDialog(onChanged));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    await screen.findByTestId('generate-save');
    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    fireEvent.click(screen.getByTestId('generate-save-submit'));

    unmount();
    await act(async () => {});
    expect(discarded()).toEqual([]);
    await act(async () => isSaved());
    expect(discarded()).toEqual(['tok-1']);
    expect(onChanged).toHaveBeenCalledOnce();
  });

  it('reports a failed save and keeps the seed on screen for another attempt', async () => {
    // The user has just been told to back the seed up; a save that failed without
    // a word would look like an identity that exists.
    const onChanged = vi.fn();
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      commit_candidate_identity: () => {
        throw { code: 'vault-changed-on-disk', message: 'x' };
      },
    });

    render(renderDialog(onChanged));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    await screen.findByTestId('generate-save');
    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    fireEvent.click(screen.getByTestId('generate-save-submit'));

    await screen.findByRole('alert');
    expect(screen.queryByTestId('generate-confirm-declined')).toBeNull();
    expect(screen.getByTestId('generate-save')).not.toBeNull();
    expect(onChanged).not.toHaveBeenCalled();
  });

  it('routes to the restart state when commit reports the candidate is gone', async () => {
    const onChanged = vi.fn();
    mockCommands({
      preview_candidate_identity: () => ({ candidate_token: 'tok-1', projection: PROJECTION }),
      reveal_candidate_seed: () => ({ seed: SEED_BECH32 }),
      commit_candidate_identity: () => {
        // The candidate was revoked (e.g. the vault locked mid-ceremony).
        throw { code: 'no-vault', message: 'x' };
      },
    });

    render(renderDialog(onChanged));
    fireEvent.click(await screen.findByTestId('generate-continue'));
    await screen.findByTestId('generate-save');
    fireEvent.click(screen.getByTestId('generate-saved-confirm'));
    fireEvent.click(screen.getByTestId('generate-save-submit'));

    // The ceremony surfaces the restart affordance and does NOT signal a change.
    await screen.findByTestId('generate-expired');
    expect(onChanged).not.toHaveBeenCalled();
  });
});
