// @vitest-environment jsdom

// The way of a new version as the settings show it: one thing to do at a time, and what
// became of the last one. The core does all of it, so what is pinned here is what it is
// asked to do and when.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

const system = vi.hoisted(() => ({ IS_MAC: false }));
vi.mock('../../lib/platform', () => system);

import type { UpdateStatus_Serialize } from '../../bindings';
import { useUpdateStore } from '../../stores/update-store';
import { answer, callsOf, deferred, playCore, say } from '../../test-support/core';
import { openScreen } from '../../test-support/screen';
import { updateStatus } from '../../test-support/update-status';
import { AboutSettings } from './about';

const tell = (over: Partial<UpdateStatus_Serialize>): void =>
  act(() => say('update-status-changed', updateStatus(over)));
// The buttons and the progress of the row, by their test ids.
const offered = (): (string | undefined)[] =>
  [...screen.getByTestId('settings-updates').querySelectorAll<HTMLElement>('[data-testid]')].map(
    (one) => one.dataset['testid'],
  );
const press = (id: string): void => void fireEvent.click(screen.getByTestId(id));
// Whether the button does nothing for now.
const waits = (id: string): boolean => {
  const asked = callsOf('update_check').length + callsOf('update_install').length;
  press(id);
  return (
    screen.getByTestId(id).getAttribute('aria-disabled') === 'true' &&
    callsOf('update_check').length + callsOf('update_install').length === asked
  );
};

const checked = (id: string): string | null => screen.getByTestId(id).getAttribute('aria-checked');

let stop: () => void;
const open = async (status: UpdateStatus_Serialize): Promise<void> => {
  playCore({ app_version: () => '1.2.0', update_status: () => status });
  stop = useUpdateStore.getState().follow();
  openScreen(<AboutSettings />);
  await screen.findByTestId('settings-updates');
};

beforeEach(() => useUpdateStore.setState(useUpdateStore.getInitialState()));
afterEach(() => {
  stop();
  cleanup();
});

describe('a new version', () => {
  it('is asked for, downloaded and installed, each when the user says so', async () => {
    await open(updateStatus());
    expect(offered()).toEqual(['update-check']);
    press('update-check');
    expect(callsOf('update_check')).toHaveLength(1);
    tell({ checking: true });
    expect(waits('update-check')).toBe(true);

    tell({ stage: { kind: 'found', version: '1.3.0' } });
    expect(offered()).toEqual(['update-download']);
    expect(callsOf('update_download')).toHaveLength(0);
    press('update-download');
    expect(callsOf('update_download')).toHaveLength(1);

    tell({ stage: { kind: 'downloading', version: '1.3.0', percent: 40 } });
    expect(offered()).toEqual(['update-progress', 'update-install']);
    expect(waits('update-install')).toBe(true);
    expect(screen.getByRole('progressbar').getAttribute('aria-valuenow')).toBe('40');

    tell({ stage: { kind: 'ready', version: '1.3.0' } });
    expect(offered()).toEqual(['update-install']);
    expect(callsOf('update_install')).toHaveLength(0);
    press('update-install');
    expect(callsOf('update_install')).toHaveLength(1);

    tell({ stage: { kind: 'installing', version: '1.3.0' } });
    expect(waits('update-install')).toBe(true);
  });

  // The keyboard's focus is what the next key goes to.
  it('is brought in from the keyboard without finding the way back at each step', async () => {
    await open(updateStatus());
    screen.getByTestId('update-check').focus();
    const stages = [
      { stage: { kind: 'none' }, checking: true },
      { stage: { kind: 'found', version: '1.3.0' } },
      { stage: { kind: 'downloading', version: '1.3.0', percent: 1 } },
      { stage: { kind: 'ready', version: '1.3.0' } },
      { stage: { kind: 'ready', version: '1.3.0' }, problem: 'not_installed' },
      { stage: { kind: 'installing', version: '1.3.0' } },
    ] as const;
    for (const step of stages) {
      tell(step);
      const { activeElement } = document;
      expect(activeElement?.tagName).toBe('BUTTON');
      expect(screen.getByTestId('settings-updates').contains(activeElement)).toBe(true);
      expect(activeElement).toHaveProperty('disabled', false);
    }
  });

  it('can be tried again after a failure, and got by hand when it cannot be installed', async () => {
    await open(updateStatus({ stage: { kind: 'found', version: '1.3.0' }, problem: 'refused' }));
    expect(offered()).toEqual(['update-download']);

    tell({ stage: { kind: 'ready', version: '1.3.0' }, problem: 'busy' });
    expect(offered()).toEqual(['update-install']);

    tell({ stage: { kind: 'ready', version: '1.3.0' }, problem: 'not_installed' });
    expect(offered()).toEqual(['update-all-versions', 'update-install']);
    press('update-all-versions');
    expect(callsOf('open_releases_page')).toHaveLength(1);
  });

  // Each of them is about something else, and says so.
  it('has words of its own for every way it can be', async () => {
    await open(updateStatus());
    const text = (over: Partial<UpdateStatus_Serialize>): string => {
      tell(over);
      return screen.getByTestId('settings-updates').querySelector('[role=status]')!.textContent;
    };
    const found = { kind: 'found', version: '1.3.0' } as const;
    const ready = { kind: 'ready', version: '1.3.0' } as const;
    const all = [
      text({}),
      text({ answered: false }),
      text({ checking: true }),
      text({ problem: 'unreachable' }),
      text({ stage: found }),
      text({ stage: found, problem: 'refused' }),
      text({ stage: ready }),
      text({ stage: ready, problem: 'busy' }),
      text({ stage: ready, problem: 'not_installed' }),
      text({ stage: { kind: 'installing', version: '1.3.0' } }),
    ];
    expect(new Set(all).size).toBe(all.length);
  });
});

describe('what the user chooses about new versions', () => {
  it('is kept by the core, and shown as the core has it', async () => {
    await open(updateStatus());
    press('settings-channel-beta');
    await waitFor(() => expect(callsOf('set_update_channel')).toEqual([{ channel: 'beta' }]));
    tell({ channel: 'beta' });
    expect(screen.getByTestId('settings-channel-beta').dataset['state']).toBe('checked');

    press('settings-updates-automatic-control');
    await waitFor(() =>
      expect(callsOf('set_updates_automatically')).toEqual([{ automatically: false }]),
    );
  });

  it('can be changed again before the core has kept it', async () => {
    await open(updateStatus());
    const kept = deferred<null>();
    answer({ set_updates_automatically: () => kept.promise, set_update_channel: () => null });
    press('settings-updates-automatic-control');
    await waitFor(() => expect(checked('settings-updates-automatic-control')).toBe('false'));
    press('settings-updates-automatic-control');
    press('settings-channel-beta');
    await waitFor(() => expect(checked('settings-channel-beta')).toBe('true'));
    press('settings-channel-stable');
    await waitFor(() => expect(checked('settings-channel-stable')).toBe('true'));
    kept.resolve(null);
    await waitFor(() =>
      expect(callsOf('set_updates_automatically')).toEqual([
        { automatically: false },
        { automatically: true },
      ]),
    );
    await waitFor(() =>
      expect(callsOf('set_update_channel')).toEqual([{ channel: 'beta' }, { channel: 'stable' }]),
    );
  });

  it('stays as it was when it could not be kept', async () => {
    await open(updateStatus());
    answer({
      set_updates_automatically: () => {
        throw { code: 'internal', message: 'x' };
      },
    });
    press('settings-updates-automatic-control');
    expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
    expect(screen.getByRole('switch').getAttribute('aria-checked')).toBe('true');
  });
});

// There every version is another app to the keychain, and a question that nobody expects gets a
// no. Elsewhere the system does not ask.
it('prepares for the question of the system on a Mac, before the new version is there', async () => {
  const ready = updateStatus({ stage: { kind: 'ready', version: '1.3.0' } });
  const told = async (isMac: boolean): Promise<string> => {
    system.IS_MAC = isMac;
    await open(ready);
    const text = screen.getByTestId('settings-updates').querySelector('[role=status]')!.textContent;
    stop();
    cleanup();
    return text;
  };
  const elsewhere = await told(false);
  const onMac = await told(true);
  expect(onMac.startsWith(elsewhere) && onMac.length > elsewhere.length).toBe(true);
  // The button has the name that the system gives it.
  expect(onMac).toContain('“Always Allow”');
});

it('a copy that does not replace itself only shows where the versions are', async () => {
  await open(updateStatus({ replaces_itself: false }));
  expect(offered()).toEqual(['update-all-versions']);
  expect(screen.queryByRole('switch')).toBeNull();
  expect(screen.queryByTestId('settings-channel')).toBeNull();
});
