// @vitest-environment jsdom

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { type ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import type {
  ArchivePreviewDto_Serialize,
  ContactConflictDto_Serialize,
  ContactDto_Serialize,
  IpcErrorCode,
} from '../../bindings';
import { useLockStore } from '../../stores/lock-store';
import { useRestoreStore } from '../../stores/restore-store';
import { backupWith, takenWith } from '../../test-support/backup';
import { answer, callsOf, deferred, playCore } from '../../test-support/core';
import { lockedAfter, lockedVault, openStatus } from '../../test-support/lock-status';
import { openScreen, typeInto } from '../../test-support/screen';
import { RestoreDialog } from './restore-dialog';
import { useChooseBackup } from './use-choose-backup';

const FILE = { id: 7, name: 'mine.cwbackup', folder: '/somewhere' };

function Screen(): ReactElement {
  return (
    <>
      <button type="button" onClick={useChooseBackup()} data-testid="begin" />
      <RestoreDialog />
    </>
  );
}

const click = (id: string) => fireEvent.click(screen.getByTestId(id));
const button = (id: string) => screen.getByTestId(id) as HTMLButtonElement;
const refuse = (code: IpcErrorCode) => () => {
  throw { code, message: 'x' };
};

async function choose(): Promise<void> {
  click('begin');
  await screen.findByTestId('backup-open-form');
}

// The ids by which the core was asked to open a backup, and to put one away.
const idsOf = (command: 'open_archive' | 'import_archive' | 'close_archive') =>
  callsOf(command).map((args) => (args as { archive: string }).archive);

const lock = () => useLockStore.getState().applyStatus(lockedAfter(useLockStore.getState()));

function open(passphrase = 'the passphrase'): void {
  typeInto('backup-passphrase', passphrase);
  fireEvent.submit(screen.getByTestId('backup-open-form'));
}

// As far as what is in it.
async function look(backup: ArchivePreviewDto_Serialize): Promise<void> {
  answer({ open_archive: () => backup, compare_archive: () => backup });
  await choose();
  open();
  await screen.findByTestId('backup-preview');
}

beforeEach(() => {
  playCore({
    choose_archive: () => FILE,
    import_archive: () => takenWith(),
    vault_status: () => lockedVault('passphrase'),
  });
  useLockStore.setState(
    { ...useLockStore.getInitialState(), vaultStatus: lockedVault('passphrase') },
    true,
  );
  useLockStore.getState().applyStatus(openStatus('passphrase'));
  useRestoreStore.setState(useRestoreStore.getInitialState(), true);
  openScreen(<Screen />);
});

afterEach(cleanup);

describe('opening it', () => {
  it('begins with a file, and with nothing if none was chosen', async () => {
    answer({ choose_archive: () => null });
    click('begin');
    await waitFor(() => expect(callsOf('choose_archive')).toHaveLength(1));
    expect(screen.queryByTestId('backup-restore-dialog')).toBeNull();
    answer({ choose_archive: () => FILE, open_archive: () => backupWith() });
    await choose();
    open('the passphrase');
    expect(callsOf('open_archive')).toEqual([
      { archive: expect.any(String), file: 7, passphrase: 'the passphrase' },
    ]);
    expect(await screen.findByTestId('backup-preview')).toBeTruthy();
  });

  it('lets the user choose one file at a time, and another one in its place', async () => {
    const choosing = deferred<unknown>();
    answer({ choose_archive: () => choosing.promise });
    click('begin');
    click('begin');
    await act(async () => choosing.resolve(FILE));
    expect(callsOf('choose_archive')).toHaveLength(1);
    typeInto('backup-passphrase', 'of the first');
    answer({ choose_archive: () => ({ ...FILE, id: 8, name: 'other.cwbackup' }) });
    click('backup-other-file');
    expect(await screen.findByText('other.cwbackup')).toBeTruthy();
    // What was typed for one file is not sent for another.
    expect((screen.getByTestId('backup-passphrase') as HTMLInputElement).value).toBe('');
  });

  it('says why nothing comes of a file that cannot be opened by its name', async () => {
    answer({ choose_archive: refuse('file-unavailable') });
    click('begin');
    expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
    expect(screen.queryByTestId('backup-restore-dialog')).toBeNull();
  });

  it('says of each reason not to open something else, and lets the user try again', async () => {
    await choose();
    const codes = [
      'wrong-passphrase',
      'archive-damaged',
      'archive-newer-format',
      'file-unavailable',
      'internal',
    ] as const;
    const said = new Set<string | null>();
    for (const code of codes) {
      answer({ open_archive: refuse(code) });
      open();
      said.add((await screen.findByRole('alert')).textContent);
      expect(button('backup-passphrase').getAttribute('aria-invalid')).toBe(
        String(code === 'wrong-passphrase'),
      );
    }
    expect(said.size).toBe(codes.length);
  });

  it('puts the backup away when the user leaves, also while it is being opened', async () => {
    const opening = deferred<ArchivePreviewDto_Serialize>();
    answer({ open_archive: () => opening.promise });
    await choose();
    open();
    fireEvent.keyDown(screen.getByTestId('backup-open-form'), { key: 'Escape' });
    await waitFor(() => expect(screen.queryByTestId('backup-restore-dialog')).toBeNull());
    const [first] = idsOf('open_archive');
    expect(idsOf('close_archive')).toEqual([first]);

    // The next one is not touched by what comes of the first.
    await look(backupWith());
    const [, second] = idsOf('open_archive');
    expect(second).not.toBe(first);
    await act(async () => opening.resolve(backupWith({ data: { contacts: 5 } })));
    expect(idsOf('close_archive')).toEqual([first, first]);
    click('backup-take-over');
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
    expect(idsOf('import_archive')).toEqual([second]);
  });

  it('a lock puts it away, and it is opened again with its passphrase', async () => {
    await look(backupWith());
    act(lock);
    expect(await screen.findByTestId('backup-open-form')).toBeTruthy();
    expect(screen.getByTestId('backup-gone')).toBeTruthy();
    expect(screen.queryByTestId('backup-preview')).toBeNull();
    open();
    expect(await screen.findByTestId('backup-preview')).toBeTruthy();
  });

  it('a lock takes away what was typed', async () => {
    await choose();
    typeInto('backup-passphrase', 'half of it');
    act(lock);
    expect((screen.getByTestId('backup-passphrase') as HTMLInputElement).value).toBe('');
  });
});

describe('taking it over', () => {
  it('takes what is new, unless the user leaves something out', async () => {
    await look(backupWith({ identities: { total: 3, new: 2 }, keys: keys(1, 1, 0) }));
    click('backup-take-keys');
    click('backup-take-over');
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
    expect(callsOf('import_archive')).toEqual([
      { archive: idsOf('open_archive')[0], withIdentities: true, withKeys: false, contacts: [] },
    ]);
  });

  it('asks for no vault where nothing secret is taken', async () => {
    act(lock);
    await look(backupWith({ identities: { total: 1, new: 0 }, data: { contacts: 2 } }));
    // They are here already, so there is nothing to choose.
    expect(button('backup-take-identities').disabled).toBe(true);
    click('backup-take-over');
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
    expect(callsOf('import_archive')).toEqual([
      { archive: idsOf('open_archive')[0], withIdentities: false, withKeys: false, contacts: [] },
    ]);
  });

  it('has the vault opened first where something secret is, and looks anew then', async () => {
    act(lock);
    await look(backupWith({ identities: { total: 1, new: 1 }, keys: keys(1, 0, 0) }));
    expect(button('backup-take-keys').disabled).toBe(true);
    // Its entry in the keychain is gone.
    const found = backupWith({ identities: { total: 1, new: 1 }, keys: keys(1, 1, 0) });
    answer({ compare_archive: () => found });
    click('backup-take-over');
    expect(await screen.findByTestId('unlock-form')).toBeTruthy();
    expect(callsOf('import_archive')).toEqual([]);
    const { changes, locks } = useLockStore.getState();
    const opened = openStatus('passphrase', { changes: changes + 1, locks });
    act(() => useLockStore.getState().applyStatus(opened));
    await waitFor(() => expect(screen.queryByTestId('unlock-form')).toBeNull());
    await waitFor(() => expect(button('backup-take-keys').disabled).toBe(false));
    click('backup-take-over');
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
    expect(callsOf('import_archive')).toEqual([
      expect.objectContaining({ withIdentities: true, withKeys: true }),
    ]);
  });

  it('is put away in the core too when a lock comes as it has been opened', async () => {
    await look(backupWith());
    act(lock);
    expect(await screen.findByTestId('backup-gone')).toBeTruthy();
    expect(idsOf('close_archive')).toEqual(idsOf('open_archive'));
  });

  it('a lock while it is taken over does not keep the outcome from the user', async () => {
    const taking = deferred<unknown>();
    await look(backupWith({ data: { contacts: 1 } }));
    answer({ import_archive: () => taking.promise });
    click('backup-take-over');
    act(lock);
    fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    expect(screen.getByTestId('backup-preview')).toBeTruthy();
    await act(async () => taking.resolve(takenWith({ data: { contacts: 1 } })));
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
  });

  it('shows what is still to come when only a part of it came in', async () => {
    const before = backupWith({ identities: { total: 2, new: 2 }, data: { contacts: 1 } });
    await look(before);
    answer({
      import_archive: refuse('internal'),
      compare_archive: () => ({ ...before, identities: { total: 2, new: 0 } }),
    });
    click('backup-take-over');
    const partly = (await screen.findByRole('alert')).textContent;
    expect(button('backup-take-identities').disabled).toBe(true);
    // Nothing had come in this time.
    click('backup-take-over');
    await waitFor(() => expect(screen.getByRole('alert').textContent).not.toBe(partly));
    expect(callsOf('import_archive').at(-1)).toMatchObject({ withIdentities: false });
  });

  it('says nothing of keys being the same that are not', async () => {
    await look(backupWith({ keys: keys(2, 0, 0) }));
    const hint = () => {
      const id = screen.getByTestId('backup-take-keys').getAttribute('aria-describedby');
      return document.getElementById(id ?? '')?.textContent;
    };
    const same = hint();
    expect(screen.queryByTestId('backup-keys-kept')).toBeNull();
    fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    await look(backupWith({ keys: keys(2, 0, 1) }));
    expect(hint()).not.toBe(same);
    expect(screen.getByTestId('backup-keys-kept')).toBeTruthy();
  });

  it('counts what got further on the other device, and says what goes with that', async () => {
    await look(backupWith());
    const nothing = screen.getByTestId('backup-adds').textContent;
    fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    for (const further of [
      { sent_updated: 1 },
      { publications_updated: 1 },
      { publications_ended: 1 },
    ]) {
      await look(backupWith({ data: further }));
      expect(screen.getByTestId('backup-adds').textContent).not.toBe(nothing);
      expect(screen.queryByTestId('backup-ends') !== null).toBe('publications_ended' in further);
      fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    }
  });

  it('goes on with the focus where the passphrase was', async () => {
    await look(backupWith());
    expect(document.activeElement?.closest('[role="dialog"]')).toBeTruthy();
    expect(document.activeElement?.tagName).toBe('H2');
    answer({
      import_archive: () => takenWith({ without_key: [{ label: 'Work', base_url: 'https://a' }] }),
    });
    click('backup-take-over');
    const done = await screen.findByTestId('backup-done');
    expect(document.activeElement).toBe(done);
    // All that came of it is said with it, also what did not work.
    const said = document.getElementById(done.getAttribute('aria-describedby') ?? '');
    expect(said?.contains(screen.getByTestId('backup-without-key'))).toBe(true);
  });

  it('cannot be left before it is over', async () => {
    const taking = deferred<unknown>();
    await look(backupWith());
    answer({ import_archive: () => taking.promise });
    click('backup-take-over');
    fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    expect(screen.getByTestId('backup-preview')).toBeTruthy();
    await act(async () => taking.resolve(takenWith()));
    expect(await screen.findByTestId('backup-restored')).toBeTruthy();
    click('backup-done');
    expect(screen.queryByTestId('backup-restore-dialog')).toBeNull();
  });

  it('that the user declined is no error, and one that is gone is opened again', async () => {
    await look(backupWith({ identities: { total: 1, new: 1 } }));
    answer({ import_archive: refuse('confirmation-denied') });
    click('backup-take-over');
    expect(await screen.findByRole('status')).toBeTruthy();
    expect(screen.queryByRole('alert')).toBeNull();
    answer({ import_archive: refuse('vault-full') });
    click('backup-take-over');
    expect(await screen.findByRole('alert')).toBeTruthy();
    answer({ import_archive: refuse('cancelled'), compare_archive: refuse('cancelled') });
    click('backup-take-over');
    expect(await screen.findByTestId('backup-open-form')).toBeTruthy();
    expect(screen.getByTestId('backup-gone')).toBeTruthy();
  });

  it('says what the user has to see to themselves', async () => {
    await look(backupWith());
    answer({
      import_archive: () =>
        takenWith({
          without_key: [
            { label: 'Work', base_url: 'https://one.example' },
            { label: 'Work', base_url: 'https://two.example' },
          ],
          data: { publications: 1 },
        }),
    });
    click('backup-take-over');
    const without = (await screen.findByTestId('backup-without-key')).textContent;
    expect(without).toContain('https://one.example');
    expect(without).toContain('https://two.example');
    expect(screen.getByTestId('backup-publications')).toBeTruthy();
  });
});

const keys = (total: number, isNew: number, others_here: number) => ({
  total,
  new: isNew,
  others_here,
});

function contactWith(
  key: string,
  changes: Partial<ContactDto_Serialize> = {},
): ContactDto_Serialize {
  const ed25519_pub = key.repeat(32);
  return {
    ed25519_pub,
    label: 'Ben',
    fingerprint: ed25519_pub,
    x25519_recipient: null,
    xwing_recipient: null,
    verified_via: null,
    verified_at: null,
    notes: null,
    added_at: '1700000000',
    ...changes,
  };
}

describe('contacts who are not the same in both', () => {
  const differing = (
    key: string,
    archived: Partial<ContactDto_Serialize>,
  ): ContactConflictDto_Serialize => ({
    here: contactWith(key),
    archived: contactWith(key, archived),
  });
  const taken = () =>
    callsOf('import_archive').map((args) => (args as { contacts: string[] }).contacts);
  const inBackup = (key: string) => {
    const conflict = screen.getByTestId(`backup-conflict-${key.repeat(32)}`);
    const option = conflict.querySelector('[data-testid="backup-conflict-backup"]');
    return option as HTMLInputElement;
  };

  it('stay as they are here, except those that the user takes from the backup', async () => {
    const conflicts = [differing('ab', { label: 'Benny' }), differing('cd', { notes: 'Work' })];
    await look(backupWith({ conflicts }));
    expect(inBackup('ab').checked).toBe(false);
    fireEvent.click(inBackup('cd'));
    click('backup-take-over');
    await screen.findByTestId('backup-restored');
    expect(taken()).toEqual([['cd'.repeat(32)]]);
  });

  it('can be taken all at once', async () => {
    const conflicts = [differing('ab', { label: 'Benny' }), differing('cd', { notes: 'Work' })];
    await look(backupWith({ conflicts }));
    click('backup-conflicts-all');
    expect(inBackup('ab').checked && inBackup('cd').checked).toBe(true);
    expect(button('backup-conflicts-all').disabled).toBe(true);
  });

  it('are shown with the whole of a note, wherever the difference is', async () => {
    const note = `${'a'.repeat(60)} here ${'b'.repeat(60)}`;
    await look(backupWith({ conflicts: [differing('ab', { notes: note })] }));
    const shown = screen.getByTestId(`backup-conflict-${'ab'.repeat(32)}`).textContent;
    expect(shown).toContain(note);
  });

  it('are told apart by their keys, and what the user typed from what is missing', async () => {
    const conflicts = [
      differing('ab', { notes: 'none' }),
      differing('cd', { verified_via: 'in_person' }),
    ];
    await look(backupWith({ conflicts }));
    const [first, second] = ['ab', 'cd'].map((key) =>
      screen.getByTestId(`backup-conflict-${key.repeat(32)}`),
    );
    expect(first?.textContent).toContain('ab'.repeat(8));
    expect(second?.textContent).toContain('cd'.repeat(8));
    for (const conflict of [first, second]) {
      const hints = [...(conflict?.querySelectorAll('input') ?? [])].map(
        (input) => input.closest('label')?.textContent,
      );
      expect(new Set(hints).size).toBe(2);
    }
    expect(first?.textContent).toContain('“none”');
  });

  it('are shown with what is different, and the user is warned of another address', async () => {
    const address = `age1${'q'.repeat(58)}`;
    await look(backupWith({ conflicts: [differing('ab', { x25519_recipient: address })] }));
    const shown = screen.getByTestId(`backup-conflict-${'ab'.repeat(32)}`).textContent;
    expect(shown).toContain(address.slice(0, 20));
    expect(screen.getByTestId('backup-conflicts-address')).toBeTruthy();
    fireEvent.keyDown(screen.getByTestId('backup-preview'), { key: 'Escape' });
    await look(backupWith({ conflicts: [differing('ab', { label: 'Benny' })] }));
    expect(screen.queryByTestId('backup-conflicts-address')).toBeNull();
  });
});
