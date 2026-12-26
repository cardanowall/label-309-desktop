// @vitest-environment jsdom

// The gate between the app and the recovery screen. What is pinned here:
//
//   - the app mounts only once the core says the data is open, whether at launch
//     or after a way out was taken on the recovery screen;
//   - a new database is offered only for the problems a new database solves, and the
//     saved copy only when there is one;
//   - a core that does not answer leads to the recovery screen, never to the app;
//   - a press that changed nothing says so instead of looking dead.
//
// Assertions are on what is mounted, which commands are called and the screen's
// data attributes, never on copy.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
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

import type { StartupProblem, StartupStatus_Serialize } from '../bindings';
import { StartupGate } from './startup-gate';
import { renderWithIntl } from '../test-support/intl';
import { updateStatus } from '../test-support/update-status';

const DATA_FOLDER = '/home/someone/.local/share/app';

function status(
  problem: StartupProblem | null,
  copy_saved_at: string | null = null,
): StartupStatus_Serialize {
  return { problem, data_folder: DATA_FOLDER, copy_saved_at };
}

// Answers for the startup commands; a function that throws rejects the call, which
// the bindings turn into an error result.
function answer(handlers: Record<string, () => unknown>): void {
  invokeMock.mockImplementation(async (cmd: string) => handlers[cmd]?.() ?? null);
}

function callsOf(cmd: string): number {
  return invokeMock.mock.calls.filter((call) => call[0] === cmd).length;
}

function renderGate(): void {
  renderWithIntl(
    <StartupGate>
      <div data-testid="the-app" />
    </StartupGate>,
  );
}

async function renderProblem(
  problem: StartupProblem,
  handlers: Record<string, () => unknown> = {},
): Promise<HTMLElement> {
  answer({ startup_status: () => status(problem), ...handlers });
  renderGate();
  return screen.findByTestId('startup-recovery');
}

const fail = (): never => {
  throw { code: 'internal', message: 'x' };
};

const crash = (): never => {
  throw new Error('the core is gone');
};

beforeEach(() => {
  invokeMock.mockReset();
});

afterEach(cleanup);

describe('StartupGate', () => {
  it('mounts the app when the data is open', async () => {
    answer({ startup_status: () => status(null) });
    renderGate();
    await screen.findByTestId('the-app');
    expect(screen.queryByTestId('startup-recovery')).toBeNull();
  });

  it('mounts nothing of the app before the core has answered', () => {
    invokeMock.mockReturnValue(new Promise(() => {}));
    renderGate();
    expect(screen.queryByTestId('the-app')).toBeNull();
    expect(screen.queryByTestId('startup-recovery')).toBeNull();
  });

  it('says that the data is being opened only when that takes a while', () => {
    vi.useFakeTimers();
    try {
      invokeMock.mockReturnValue(new Promise(() => {}));
      renderGate();
      expect(screen.getByTestId('startup-opening').textContent).toBe('');
      act(() => {
        vi.advanceTimersByTime(1000);
      });
      expect(screen.getByTestId('startup-opening').textContent).not.toBe('');
    } finally {
      vi.useRealTimers();
    }
  });

  it.each([
    ['answers with an error', fail],
    ['cannot be reached', crash],
  ])('offers another attempt when the core %s', async (_case, startup_status) => {
    answer({ startup_status, startup_retry: () => status(null) });
    renderGate();
    const recovery = await screen.findByTestId('startup-recovery');
    expect(recovery.dataset.problem).toBe('unknown');
    expect(screen.queryByTestId('the-app')).toBeNull();
    expect(screen.queryByTestId('startup-new-database')).toBeNull();

    fireEvent.click(screen.getByTestId('startup-retry'));
    await screen.findByTestId('the-app');
  });

  it('shows the reason and the data folder instead of the app, and focuses the heading', async () => {
    const recovery = await renderProblem('disk-full');
    expect(recovery.dataset.problem).toBe('disk-full');
    expect(screen.queryByTestId('the-app')).toBeNull();
    expect(screen.getByTestId('startup-data-folder').textContent).toBe(DATA_FOLDER);
    expect(document.activeElement).toBe(screen.getByRole('heading', { level: 1 }));
  });

  it.each([
    ['database-damaged', true],
    ['database-newer', true],
    ['data-folder-in-use', false],
    ['data-folder-unavailable', false],
    ['disk-full', false],
  ] as const)('for %s a new database is offered: %s', async (problem, offered) => {
    await renderProblem(problem);
    expect(screen.queryByTestId('startup-new-database') !== null).toBe(offered);
  });

  it('mounts the app when another attempt opens the data', async () => {
    await renderProblem('data-folder-in-use', { startup_retry: () => status(null) });
    fireEvent.click(screen.getByTestId('startup-retry'));
    await screen.findByTestId('the-app');
    expect(screen.queryByTestId('startup-recovery')).toBeNull();
  });

  it('mounts the app when a new database opens the data', async () => {
    await renderProblem('database-damaged', { startup_use_new_database: () => status(null) });
    fireEvent.click(screen.getByTestId('startup-new-database'));
    await screen.findByTestId('the-app');
    expect(callsOf('startup_retry')).toBe(0);
  });

  it('offers no copy of the database when there is none', async () => {
    await renderProblem('database-damaged');
    expect(screen.queryByTestId('startup-use-copy')).toBeNull();
  });

  it.each([
    ['1700000000', /2023/],
    // A disk that keeps no times.
    ['0', /19(69|70)/],
  ])('says from when the copy is that was saved at %s', async (savedAt, year) => {
    await renderProblem('database-damaged', {
      startup_status: () => status('database-damaged', savedAt),
    });
    expect(screen.getByRole('region', { name: /copy/i }).textContent).toMatch(year);
  });

  it('mounts the app when the saved copy opens the data', async () => {
    await renderProblem('database-damaged', {
      startup_status: () => status('database-damaged', '1700000000'),
      startup_use_copy: () => status(null),
    });
    fireEvent.click(screen.getByTestId('startup-use-copy'));
    await screen.findByTestId('the-app');
    expect(callsOf('startup_use_new_database')).toBe(0);
  });

  it('says so when another attempt meets the same problem', async () => {
    await renderProblem('disk-full', { startup_retry: () => status('disk-full') });
    expect(screen.getByRole('status').textContent).toBe('');
    fireEvent.click(screen.getByTestId('startup-retry'));
    await waitFor(() => {
      expect(screen.getByRole('status').dataset.outcome).toBe('still');
    });
    expect(screen.getByRole('status').textContent).not.toBe('');
    expect(screen.getByTestId<HTMLButtonElement>('startup-retry').disabled).toBe(false);
  });

  it('lets the buttons be used again after a press that crashed', async () => {
    await renderProblem('disk-full', { startup_retry: crash });
    fireEvent.click(screen.getByTestId('startup-retry'));
    await waitFor(() => {
      expect(screen.getByRole('status').dataset.outcome).toBe('still');
    });
    expect(screen.getByTestId<HTMLButtonElement>('startup-retry').disabled).toBe(false);
  });

  it('does not let a late answer speak for a later press', async () => {
    let failFolder: (reason: unknown) => void = () => {};
    await renderProblem('disk-full', {
      startup_show_data_folder: () =>
        new Promise((_resolve, reject) => {
          failFolder = reject;
        }),
      startup_retry: () => status('disk-full'),
    });
    fireEvent.click(screen.getByTestId('startup-show-folder'));
    fireEvent.click(screen.getByTestId('startup-retry'));
    await waitFor(() => {
      expect(screen.getByRole('status').dataset.outcome).toBe('still');
    });
    await act(async () => {
      failFolder({ code: 'internal', message: 'x' });
      await Promise.resolve();
    });
    expect(screen.getByRole('status').dataset.outcome).toBe('still');
  });

  it('shows the new reason when another attempt meets a different problem', async () => {
    const recovery = await renderProblem('data-folder-in-use', {
      startup_retry: () => status('database-damaged'),
    });
    fireEvent.click(screen.getByTestId('startup-retry'));
    await waitFor(() => {
      expect(recovery.dataset.problem).toBe('database-damaged');
    });
    expect(screen.getByRole('status').textContent).toBe('');
    expect(screen.getByTestId('startup-new-database')).not.toBeNull();
  });

  it('does not start a second attempt while one is running', async () => {
    await renderProblem('database-damaged', { startup_retry: () => new Promise(() => {}) });
    fireEvent.click(screen.getByTestId('startup-retry'));
    fireEvent.click(screen.getByTestId('startup-retry'));
    fireEvent.click(screen.getByTestId('startup-new-database'));
    expect(callsOf('startup_retry')).toBe(1);
    expect(callsOf('startup_use_new_database')).toBe(0);
  });

  it('says so when the data folder cannot be shown', async () => {
    await renderProblem('data-folder-unavailable', { startup_show_data_folder: fail });
    fireEvent.click(screen.getByTestId('startup-show-folder'));
    await waitFor(() => {
      expect(screen.getByRole('status').dataset.outcome).toBe('folderFailed');
    });
  });
});

it('a newer version can be got where the data does not open', async () => {
  const stage = { kind: 'found', version: '1.3.0' } as const;
  answer({
    startup_status: () => status('database-newer'),
    update_status: () => updateStatus({ stage }),
  });
  renderGate();
  fireEvent.click(await screen.findByTestId('update-download'));
  expect(callsOf('update_download')).toBe(1);
});
