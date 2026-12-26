// @vitest-environment jsdom

// Making a certificate for some of a published list. The core finds the files in the list
// and makes the certificate; here it is what is asked of it, and what the user learns.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { CertificateBuildDialog } from './certificate-build-dialog';
import { answer, callsOf, deferred, playCore } from '../test-support/core';
import { chosen } from '../test-support/publishing';
import { openScreen, typeInto } from '../test-support/screen';

const CONTRACT = chosen('contract.pdf');
const PHOTO = chosen('photo.jpg');

beforeEach(() => {
  playCore({
    pick_files: () => [CONTRACT, PHOTO],
    hash_file: () => ({ sha256_hex: 'aa', blake2b256_hex: 'bb', size: '3' }),
    export_certificate: () => ({ saved: 'contract-certificate.json' }),
  });
});

afterEach(cleanup);

const press = (testId: string) => fireEvent.click(screen.getByTestId(testId));
const canSave = () => !screen.getByTestId<HTMLButtonElement>('certificate-build-save').disabled;
const isOpen = () => screen.queryByTestId('certificate-build-dialog') !== null;
// What was asked for, but for the number of the request, which is new every time.
const asked = () =>
  (callsOf('export_certificate') as { poeId: string; leaves: unknown }[]).map(
    ({ poeId, leaves }) => ({ poeId, leaves }),
  );

function openDialog(): void {
  openScreen(<CertificateBuildDialog poeId="poe-1" treeSize={5} />);
  press('certificate-build-open');
}

async function chooseFiles(): Promise<void> {
  press('certificate-build-choose');
  await waitFor(() => expect(canSave()).toBe(true));
}

describe('CertificateBuildDialog', () => {
  it('has a certificate made for the files that were chosen, and says where it went', async () => {
    openDialog();
    expect(canSave()).toBe(false);
    await chooseFiles();
    press('certificate-build-save');
    const toast = await screen.findByTestId('toast');
    expect(toast.textContent).toContain('contract-certificate.json');
    expect(asked()).toEqual([{ poeId: 'poe-1', leaves: { files: [CONTRACT.id, PHOTO.id] } }]);
    expect(isOpen()).toBe(false);
  });

  it('shows which files are not in the list, and goes on without them', async () => {
    answer({
      export_certificate: ({ leaves }: { leaves: { files: number[] } }) =>
        leaves.files.includes(PHOTO.id) ? { 'not-in-list': [PHOTO.id] } : { saved: 'a.json' },
    });
    openDialog();
    await chooseFiles();
    press('certificate-build-save');
    await screen.findByTestId('certificate-build-not-in-list');
    const rows = screen.getAllByTestId('certificate-build-file-row');
    const isMissing = rows.map((row) => row.querySelector('[data-state="not-in-list"]') !== null);
    expect(isMissing).toEqual([false, true]);
    expect(canSave()).toBe(false);

    fireEvent.click(screen.getAllByTestId('certificate-build-file-remove')[1]!);
    expect(canSave()).toBe(true);
    press('certificate-build-save');
    await waitFor(() => expect(isOpen()).toBe(false));
    expect(asked().at(-1)).toEqual({ poeId: 'poe-1', leaves: { files: [CONTRACT.id] } });
  });

  it('leaves out what was taken out while another file was still read', async () => {
    const reading = deferred<unknown>();
    const HASHES = { sha256_hex: 'aa', blake2b256_hex: 'bb', size: '3' };
    answer({
      hash_file: ({ file }: { file: number }) => (file === PHOTO.id ? reading.promise : HASHES),
    });
    openDialog();
    press('certificate-build-choose');
    await screen.findAllByTestId('certificate-build-file-row');
    fireEvent.click(screen.getAllByTestId('certificate-build-file-remove')[0]!);
    await act(async () => reading.resolve(HASHES));
    await waitFor(() => expect(canSave()).toBe(true));
    press('certificate-build-save');
    await waitFor(() => expect(asked()).toHaveLength(1));
    expect(asked()[0]?.leaves).toEqual({ files: [PHOTO.id] });
  });

  it('looks again for a file that is chosen again, for it may have changed', async () => {
    answer({ export_certificate: () => ({ 'not-in-list': [PHOTO.id] }) });
    openDialog();
    await chooseFiles();
    press('certificate-build-save');
    await screen.findByTestId('certificate-build-not-in-list');
    press('certificate-build-choose');
    await waitFor(() => expect(canSave()).toBe(true));
  });

  it('counts the places in the list from one, and knows how many there are', async () => {
    openDialog();
    press('certificate-build-by-number');
    for (const wrong of ['', '0', '6', '2.5', '-1', 'two']) {
      typeInto('certificate-build-number', wrong);
      expect(canSave(), wrong).toBe(false);
    }
    typeInto('certificate-build-number', '5');
    press('certificate-build-save');
    await waitFor(() => expect(isOpen()).toBe(false));
    expect(asked()).toEqual([{ poeId: 'poe-1', leaves: { at: 4 } }]);
  });

  it('stays open when the user does not save it', async () => {
    answer({ export_certificate: () => 'not-saved' });
    openDialog();
    await chooseFiles();
    press('certificate-build-save');
    await waitFor(() => expect(asked()).toHaveLength(1));
    await waitFor(() => expect(canSave()).toBe(true));
    expect(isOpen()).toBe(true);
    expect(screen.queryByRole('alert')).toBeNull();
    expect(screen.queryByTestId('toast')).toBeNull();
  });

  it('gives up a request nobody waits for once it is closed', async () => {
    const answered = deferred<unknown>();
    answer({ export_certificate: () => answered.promise });
    openDialog();
    await chooseFiles();
    press('certificate-build-save');
    await waitFor(() => expect(asked()).toHaveLength(1));
    expect(callsOf('cancel_download')).toEqual([]);
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    const [{ downloadId }] = callsOf('export_certificate') as [{ downloadId: string }];
    await waitFor(() => expect(callsOf('cancel_download')).toEqual([{ downloadId }]));
    await act(async () => answered.reject({ code: 'cancelled', message: '' }));
    expect(screen.queryByTestId('toast')).toBeNull();
  });

  it.each([
    ['not-confirmed-yet', 'buildNotConfirmed'],
    ['leaves-unavailable', 'buildNoLeaves'],
    ['content-mismatch', 'buildOtherRecord'],
    ['verify-unavailable', 'buildNoAnswer'],
    ['internal', 'buildFailed'],
  ])('says why there is none after %s', async (code, problem) => {
    answer({
      export_certificate: () => {
        throw { code, message: '' };
      },
    });
    openDialog();
    await chooseFiles();
    press('certificate-build-save');
    const said = await screen.findByTestId('certificate-build-problem');
    expect(said.dataset['problem']).toBe(problem);
    expect(canSave()).toBe(true);
  });
});
