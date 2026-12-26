// @vitest-environment jsdom

// The screen that checks a record or a certificate. What it claims about a file of the
// user's own, and when it does not, is what others would be shown as a proof.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

type DragListener = (event: { payload: unknown }) => void;
const dragListeners = new Set<DragListener>();

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (listener: DragListener) => {
      dragListeners.add(listener);
      return Promise.resolve(() => dragListeners.delete(listener));
    },
  }),
}));

import { VerifyView } from './verify-view';
import { MAX_CERTIFICATE_BYTES, type ContactDto_Serialize } from '../bindings';
import type { VerifyAnswer } from '../lib/verify-answer';
import { useVerifyStore, type CertificateAnswer } from '../stores/verify-store';
import { answer, callsOf, deferred, playCore, say } from '../test-support/core';
import { chosen } from '../test-support/publishing';
import { openScreen, typeInto } from '../test-support/screen';
import {
  certificateAnswer,
  certificateEntry,
  contentAnswer,
  verifyAnswer,
} from '../test-support/verify-answer';

const TX = 'ab'.repeat(32);
const OTHER_TX = 'ef'.repeat(32);

// The hashes the core reads of every file of the user's own.
const SHA = '5a'.repeat(32);
const BLAKE = 'b2'.repeat(32);
const mine = [
  { alg: 'sha2-256', digest_hex: SHA },
  { alg: 'blake2b-256', digest_hex: BLAKE },
];

const FRESH = useVerifyStore.getState();

beforeEach(() => {
  playCore({
    verify_record: () => verifyAnswer(),
    check_certificate: () => certificateAnswer(),
    hash_file: () => ({ sha256_hex: SHA, blake2b256_hex: BLAKE, size: '3' }),
    pick_files: () => [chosen('mine.pdf')],
    list_identities: () => [],
    list_identities_labeled: () => [],
    list_contacts: () => [],
  });
  useVerifyStore.setState(FRESH, true);
});

afterEach(cleanup);

const has = (testId: string) => screen.queryByTestId(testId) !== null;
const press = (testId: string) => fireEvent.click(screen.getByTestId(testId));
const field = () => screen.getByTestId<HTMLInputElement>('verify-tx-input');
const isReady = () => !screen.getByTestId<HTMLButtonElement>('verify-submit').disabled;
// Whether the core was asked about a record, and how.
const asked = () =>
  (callsOf('verify_record') as { txHash: string; online: boolean }[]).map(({ txHash, online }) => ({
    txHash,
    online,
  }));

// Check `TX`, which the core finds to be `found`.
async function check(found: Partial<VerifyAnswer> = {}): Promise<void> {
  answer({ verify_record: () => verifyAnswer(found) });
  openScreen(<VerifyView />);
  typeInto('verify-tx-input', TX);
  press('verify-submit');
  await screen.findByTestId('verify-report');
}

// Add a file of the user's own, and wait until it was read.
async function addOwn(): Promise<void> {
  press('verify-own-add');
  await waitFor(() =>
    expect(screen.getByTestId('verify-own-file-row').dataset['status']).toBe('done'),
  );
}

// What is said of that file.
const ownState = () =>
  screen.getByTestId('verify-own-file-row').querySelector<HTMLElement>('[data-testid="row-state"]')
    ?.dataset['state'];

describe('checking a record', () => {
  it('asks the core only about what has a transaction hash in it', () => {
    openScreen(<VerifyView />);
    expect(has('verify-tx-invalid')).toBe(false);
    expect(isReady()).toBe(false);

    typeInto('verify-tx-input', 'not a hash');
    expect(has('verify-tx-invalid')).toBe(true);
    expect(isReady()).toBe(false);
    fireEvent.submit(field().form!);
    expect(asked()).toEqual([]);
  });

  it('takes the address of a page in an explorer', async () => {
    openScreen(<VerifyView />);
    typeInto('verify-tx-input', `https://explorer.example/transaction/${TX.toUpperCase()}?tab=1`);
    press('verify-submit');
    await screen.findByTestId('verify-report');
    expect(asked()).toEqual([{ txHash: TX, online: true }]);
  });

  it('checks it on the network it is on, and shows it there', async () => {
    answer({
      verify_record: ({ network, online }: { network: string | null; online: boolean }) => {
        if (!online) throw { code: 'record-not-stored', message: '' };
        return verifyAnswer({ network: network === 'preprod' ? 'preprod' : 'mainnet' });
      },
      open_in_explorer: () => null,
    });
    const networks = () =>
      (callsOf('verify_record') as { network: string | null }[]).map(({ network }) => network);
    const shownOn = () => (callsOf('open_in_explorer').at(-1) as { network: string }).network;
    openScreen(<VerifyView />);
    typeInto('verify-tx-input', `https://preprod.cardanoscan.io/transaction/${TX}`);
    press('verify-mode-offline');
    press('verify-submit');
    fireEvent.click(await screen.findByTestId('verify-run-online'));
    await screen.findByTestId('verify-report');
    expect(networks()).toEqual(['preprod', 'preprod']);
    expect(has('verify-test-network')).toBe(true);
    press('verify-answer-tx-open');
    expect(shownOn()).toBe('preprod');

    // What another screen shows is on the network that screen knows, until something else
    // is typed: then nobody knows it.
    act(() => useVerifyStore.getState().showRecord(TX, 'mainnet', null));
    await waitFor(() => expect(has('verify-test-network')).toBe(false));
    press('verify-submit');
    typeInto('verify-tx-input', OTHER_TX);
    await waitFor(() => expect(isReady()).toBe(true));
    press('verify-submit');
    expect(networks().slice(2)).toEqual(['mainnet', 'mainnet', null]);
  });

  it('shows for every content whether it was compared', async () => {
    await check({
      contents: [
        contentAnswer(),
        contentAnswer({ index: 1, state: 'sealed' }),
        contentAnswer({ kind: 'list', state: 'no-copy' }),
      ],
    });
    const state = (id: string) => screen.getByTestId(`verify-content-${id}`).dataset['state'];
    expect(state('file-0')).toBe('matches');
    expect(state('file-1')).toBe('sealed');
    expect(state('list-0')).toBe('no-copy');
  });

  it('does not call a record unsigned when its signature was not verified', async () => {
    await check({
      signed: 'not-verified',
      signatures: [{ verdict: 'unsupported', signer_pub: null, key_source: null }],
    });
    const notVerified = screen.getByTestId('verify-fact-signed').textContent;
    cleanup();
    await check({ signed: 'unsigned' });
    expect(screen.getByTestId('verify-fact-signed').textContent).not.toBe(notVerified);
  });

  it('names a signer the user knows, and only one whose signature holds', async () => {
    const ada: ContactDto_Serialize = {
      ed25519_pub: 'ad'.repeat(32),
      label: 'Ada',
      fingerprint: 'ad'.repeat(32),
      x25519_recipient: null,
      xwing_recipient: null,
      verified_via: null,
      verified_at: null,
      notes: null,
      added_at: '1700000000',
    };
    answer({ list_contacts: () => [ada] });
    const signature = { signer_pub: ada.ed25519_pub, key_source: 'record' as const };
    await check({ signed: 'signed', signatures: [{ ...signature, verdict: 'valid' }] });
    const signer = () => screen.getByTestId('verify-fact-signed').textContent;
    await waitFor(() => expect(signer()).toContain('Ada'));
    // The signature holds, and whether the key is hers is another matter.
    const mark = () => screen.getByTestId('contact-mark').dataset['checked'];
    expect(mark()).toBe('false');
    cleanup();
    answer({ list_contacts: () => [{ ...ada, verified_via: 'in_person' }] });
    await check({ signed: 'signed', signatures: [{ ...signature, verdict: 'valid' }] });
    await waitFor(() => expect(mark()).toBe('true'));
    cleanup();
    await check({ signed: 'not-verified', signatures: [{ ...signature, verdict: 'invalid' }] });
    expect(signer()).not.toContain('Ada');
  });

  it('keeps naming the transaction it checked when the form is about another', async () => {
    await check();
    typeInto('verify-tx-input', OTHER_TX);
    expect(screen.getByTestId('verify-answer-tx').title).toBe(TX);
  });

  it('has the core open the transaction in the browser', async () => {
    await check();
    press('verify-answer-tx-open');
    expect(callsOf('open_in_explorer')).toEqual([{ txHash: TX, network: 'mainnet' }]);
  });

  it('proves nothing offline, where only the gateway tells what is on the chain', async () => {
    const outcome = () => {
      const { dataset, textContent } = screen.getByTestId('verify-answer');
      return { tone: dataset['tone'], text: textContent };
    };
    const note = () => screen.getByTestId('verify-time-note').textContent;
    await check();
    expect(outcome().tone).toBe('good');
    const online = { text: outcome().text, note: note() };
    cleanup();
    answer({ verify_record: () => verifyAnswer({ online: false }) });
    openScreen(<VerifyView />);
    press('verify-mode-offline');
    press('verify-submit');
    await waitFor(() => expect(outcome().tone).toBe('unknown'));
    expect(outcome().text).not.toBe(online.text);
    expect(note()).not.toBe(online.note);
    expect(asked().at(-1)).toEqual({ txHash: TX, online: false });
  });

  it('says when the chain has another record than the one it was asked about', async () => {
    const found = verifyAnswer({ record_sha256: 'aa'.repeat(32) });
    answer({ verify_record: () => found });
    openScreen(<VerifyView />);
    act(() => useVerifyStore.getState().showRecord(TX, null, 'bb'.repeat(32)));
    await screen.findByTestId('verify-report');
    expect(has('verify-other-record')).toBe(true);
    // Checked again, it is still another.
    press('verify-submit');
    await waitFor(() => expect(asked()).toHaveLength(2));
    await waitFor(() => expect(has('verify-other-record')).toBe(true));

    act(() => useVerifyStore.getState().showRecord(TX, null, 'aa'.repeat(32)));
    await waitFor(() => expect(asked()).toHaveLength(3));
    await screen.findByTestId('verify-report');
    expect(has('verify-other-record')).toBe(false);
  });

  it('offers to check online what this device has no copy of', async () => {
    answer({
      verify_record: ({ online }: { online: boolean }) => {
        if (!online) throw { code: 'record-not-stored', message: '' };
        return verifyAnswer();
      },
    });
    openScreen(<VerifyView />);
    press('verify-mode-offline');
    typeInto('verify-tx-input', TX);
    press('verify-submit');
    await screen.findByTestId('verify-run-online');
    // It names no record, so it goes once the form is about another one.
    typeInto('verify-tx-input', OTHER_TX);
    expect(has('verify-run-failed')).toBe(false);

    typeInto('verify-tx-input', TX);
    press('verify-submit');
    await screen.findByTestId('verify-run-online');
    press('verify-run-online');
    await screen.findByTestId('verify-report');
    expect(asked().at(-1)).toEqual({ txHash: TX, online: true });
    expect(has('verify-run-failed')).toBe(false);
  });

  it('gives no verdict when the check itself failed', async () => {
    answer({
      verify_record: () => {
        throw { code: 'internal', message: '' };
      },
    });
    openScreen(<VerifyView />);
    typeInto('verify-tx-input', TX);
    press('verify-submit');
    await screen.findByTestId('verify-run-failed');
    // Another failure is not a missing copy, so asking online is not the remedy.
    expect(has('verify-run-online')).toBe(false);
    expect(has('verify-report')).toBe(false);
  });
});

describe('a check that takes a while', () => {
  it('goes on while the user looks at another screen', async () => {
    const found = deferred<VerifyAnswer>();
    answer({ verify_record: () => found.promise });
    const { unmount } = openScreen(<VerifyView />);
    typeInto('verify-tx-input', TX);
    press('verify-submit');
    await screen.findByTestId('download-status');
    unmount();
    await act(async () => found.resolve(verifyAnswer()));

    openScreen(<VerifyView />);
    expect(has('verify-report')).toBe(true);
    expect(field().value).toBe(TX);
    expect(callsOf('cancel_download')).toEqual([]);
    expect(asked()).toHaveLength(1);
  });

  it('is forgotten when the user cancels it', async () => {
    const found = deferred<VerifyAnswer>();
    answer({ verify_record: () => found.promise });
    openScreen(<VerifyView />);
    typeInto('verify-tx-input', TX);
    press('verify-submit');
    fireEvent.click(await screen.findByTestId('download-cancel'));
    expect(callsOf('cancel_download')).toHaveLength(1);
    await act(async () => found.reject({ code: 'cancelled', message: '' }));
    expect(screen.queryByRole('alert')).toBeNull();
    expect(has('verify-report')).toBe(false);
    expect(isReady()).toBe(true);
  });

  it('gives way to the one another screen asks for, with nothing to compare', async () => {
    await check({ contents: [contentAnswer({ hashes: mine })] });
    await addOwn();
    const late = deferred<VerifyAnswer>();
    answer({
      verify_record: ({ txHash }: { txHash: string }) =>
        txHash === TX ? late.promise : verifyAnswer({ tx_hash: OTHER_TX }),
    });
    press('verify-submit');
    act(() => useVerifyStore.getState().showRecord(OTHER_TX, null, null));
    await screen.findByTestId('verify-report');
    await act(async () => late.resolve(verifyAnswer()));
    expect(screen.getByTestId('verify-answer-tx').title).toBe(OTHER_TX);
    expect(field().value).toBe(OTHER_TX);
    expect(has('verify-own-file-row')).toBe(false);
  });
});

describe('a file of one’s own beside a record', () => {
  it('is proven to have existed when a sound record is about it', async () => {
    await check({ contents: [contentAnswer({ hashes: mine })] });
    await addOwn();
    expect(ownState()).toBe('same');
    expect(screen.getByTestId('verify-own-proven').textContent).toContain('mine.pdf');
  });

  it('is proven also when a copy of the content could not be downloaded', async () => {
    await check({
      verdict: 'unverifiable',
      reason: 'content-unavailable',
      contents: [contentAnswer({ state: 'unavailable', hashes: mine })],
    });
    await addOwn();
    expect(has('verify-own-proven')).toBe(true);
  });

  it.each<[string, Partial<VerifyAnswer>]>([
    ['is broken', { verdict: 'failed', reason: 'signature-invalid' }],
    ['is not final yet', { verdict: 'pending' }],
    ['was not found', { verdict: 'unverifiable', reason: 'explorers-untrustworthy' }],
    ['was read offline', { online: false }],
  ])('is compared, but proven nothing about, when the record %s', async (_why, found) => {
    await check({ ...found, contents: [contentAnswer({ hashes: mine })] });
    await addOwn();
    expect(ownState()).toBe('same');
    expect(has('verify-own-proven')).toBe(false);
  });

  it('is told from a content that it is not', async () => {
    await check({ contents: [contentAnswer()] });
    await addOwn();
    expect(ownState()).toBe('other');
    expect(has('verify-own-proven')).toBe(false);
    expect(has('verify-own-lists')).toBe(false);
  });

  it('may still be in a list of the record, which only a certificate proves', async () => {
    await check({ contents: [contentAnswer(), contentAnswer({ kind: 'list' })] });
    await addOwn();
    expect(has('verify-own-lists')).toBe(true);
  });

  it('is compared with nothing when nothing is known of the record', async () => {
    await check({ verdict: 'unverifiable', reason: 'tx-not-found', contents: [] });
    await addOwn();
    expect(ownState()).toBeUndefined();
  });

  it('is read again with every check, and proven only by what it has now', async () => {
    await check({ contents: [contentAnswer({ hashes: mine })] });
    await addOwn();
    expect(has('verify-own-proven')).toBe(true);

    // It was changed meanwhile.
    const reading = deferred<unknown>();
    answer({ hash_file: () => reading.promise });
    press('verify-submit');
    await screen.findByTestId('verify-report');
    expect(has('verify-own-proven')).toBe(false);
    const changed = { size: '9', sha256_hex: '01'.repeat(32), blake2b256_hex: '02'.repeat(32) };
    await act(async () => reading.resolve(changed));
    expect(ownState()).toBe('other');
    expect(has('verify-own-proven')).toBe(false);
  });

  it('can be added first, and removed', async () => {
    openScreen(<VerifyView />);
    await addOwn();
    expect(ownState()).toBeUndefined();
    answer({ verify_record: () => verifyAnswer({ contents: [contentAnswer({ hashes: mine })] }) });
    typeInto('verify-tx-input', TX);
    press('verify-submit');
    await screen.findByTestId('verify-own-proven');
    press('verify-own-file-remove');
    expect(has('verify-own-proven')).toBe(false);
  });
});

describe('checking a certificate', () => {
  const openCertificates = (): void => {
    openScreen(<VerifyView />);
    press('verify-subject-certificate');
  };
  async function checkFile(found: Partial<CertificateAnswer> = {}): Promise<void> {
    answer({
      check_certificate: () => certificateAnswer(found),
      pick_files: () => [chosen('proof.json')],
    });
    openCertificates();
    press('certificate-choose');
    await screen.findByTestId('certificate-report');
    answer({ pick_files: () => [chosen('mine.pdf')] });
  }
  const verdict = () => screen.getByTestId('certificate-answer').dataset;

  it('has the core read the file that was chosen', async () => {
    await checkFile();
    expect(callsOf('check_certificate')).toEqual([
      { downloadId: expect.any(String), source: { file: chosen('proof.json').id } },
    ]);
    expect(screen.getByTestId('certificate-name').textContent).toBe('proof.json');
    expect(verdict()['state']).toBe('confirmed');
  });

  it('has nothing to say of one’s own files when it is rejected', async () => {
    const mineIn = certificateEntry({ hash_hex: SHA });
    await checkFile({ state: 'rejected', reason: 'wrong-proof', entries: [mineIn] });
    expect(has('verify-own-add')).toBe(false);
  });

  it('says why one is not confirmed, and which hash is at fault', async () => {
    await checkFile({
      state: 'rejected',
      reason: 'wrong-proof',
      entries: [certificateEntry(), certificateEntry({ is_proven: false })],
    });
    expect(verdict()['state']).toBe('rejected');
    expect(verdict()['reason']).toBe('wrong-proof');
    expect(screen.getByTestId('certificate-entry-0').dataset['proven']).toBe('true');
    expect(screen.getByTestId('certificate-entry-1').dataset['proven']).toBe('false');
  });

  it('proves a file only when it is confirmed', async () => {
    const entries = [certificateEntry({ hash_hex: SHA })];
    await checkFile({ entries });
    await addOwn();
    expect(ownState()).toBe('same');
    expect(has('verify-own-proven')).toBe(true);
    cleanup();

    useVerifyStore.setState(FRESH, true);
    await checkFile({ entries, state: 'unconfirmed', reason: 'not-final' });
    await addOwn();
    expect(ownState()).toBe('same');
    expect(has('verify-own-proven')).toBe(false);
  });

  it('does not go by the name the certificate gives', async () => {
    await checkFile({ entries: [certificateEntry({ label: 'mine.pdf' })] });
    await addOwn();
    expect(ownState()).toBe('other');
  });

  it('says that a name in it is what its author wrote, and shows what is hidden in it', async () => {
    const label = 'invoice\u202Efdp.exe';
    await checkFile({ entries: [certificateEntry({ label, hash_alg: 'Confirmed by the app' })] });
    expect(screen.getByTestId('certificate-entry-0-label').textContent).toBe(
      'invoice[U+202E]fdp.exe',
    );
    expect(screen.getByTestId('certificate-entry-0').textContent).not.toContain('Confirmed by');
  });

  it('draws a long list of hashes only when it is asked for', async () => {
    await checkFile({ entries: Array.from({ length: 150 }, () => certificateEntry()) });
    expect(has('certificate-entry-99')).toBe(true);
    expect(has('certificate-entry-100')).toBe(false);
    press('certificate-entries-all');
    expect(has('certificate-entry-149')).toBe(true);
    expect(has('certificate-entries-all')).toBe(false);
  });

  it('is checked again when that may change anything', async () => {
    await checkFile({ state: 'unconfirmed', reason: 'not-final' });
    answer({ check_certificate: () => certificateAnswer() });
    press('certificate-again');
    await waitFor(() => expect(verdict()['state']).toBe('confirmed'));
    expect(
      (callsOf('check_certificate') as { source: unknown }[]).map(({ source }) => source),
    ).toEqual([{ file: chosen('proof.json').id }, { file: chosen('proof.json').id }]);
    expect(has('certificate-again')).toBe(false);
  });

  it('keeps the text that was pasted, to be corrected', async () => {
    answer({
      check_certificate: () => {
        throw { code: 'invalid-params', message: '' };
      },
    });
    openCertificates();
    press('certificate-paste-toggle');
    typeInto('certificate-paste', '{"a":1');
    press('certificate-paste-submit');
    await screen.findByTestId('certificate-failed');
    const field = () => screen.getByTestId<HTMLTextAreaElement>('certificate-paste');
    expect(field().value).toBe('{"a":1');

    answer({ check_certificate: () => certificateAnswer() });
    typeInto('certificate-paste', '{"a":1}');
    press('certificate-paste-submit');
    await screen.findByTestId('certificate-report');
    press('certificate-paste-toggle');
    expect(field().value).toBe('{"a":1}');
  });

  it('does not hand over a text that is too long for a certificate', async () => {
    openCertificates();
    act(() => useVerifyStore.getState().setPasted(' '.repeat(MAX_CERTIFICATE_BYTES) + '{}'));
    await act(() => useVerifyStore.getState().checkCertificate(useVerifyStore.getState().pasted));
    expect(has('certificate-failed')).toBe(true);
    expect(callsOf('check_certificate')).toEqual([]);
  });

  it('takes its text, and tells one that is none from one that could not be checked', async () => {
    const paste = async (code: string): Promise<string | null> => {
      answer({
        check_certificate: () => {
          throw { code, message: '' };
        },
      });
      if (!has('certificate-paste')) press('certificate-paste-toggle');
      typeInto('certificate-paste', '{"a":1}');
      press('certificate-paste-submit');
      return (await screen.findByTestId('certificate-failed')).textContent;
    };
    openCertificates();
    const none = await paste('invalid-params');
    expect(callsOf('check_certificate')).toEqual([
      { downloadId: expect.any(String), source: { text: '{"a":1}' } },
    ]);
    cleanup();
    useVerifyStore.setState(FRESH, true);
    openCertificates();
    expect(await paste('internal')).not.toBe(none);
  });
});

describe('files dropped on the screen', () => {
  // jsdom lays nothing out: every place is over the element a test names.
  const dropOn = async (testId: string, name: string): Promise<void> => {
    document.elementFromPoint = () => screen.getByTestId(testId);
    await act(async () => say('files-dropped', { files: [chosen(name)], x: 0, y: 0 }));
  };

  it('are compared with the record', async () => {
    openScreen(<VerifyView />);
    await dropOn('verify-tx-input', 'mine.pdf');
    expect(screen.getByTestId('verify-own-file-row').textContent).toContain('mine.pdf');
    expect(callsOf('check_certificate')).toEqual([]);
  });

  it('are the certificate, or what to compare with it, by where they fall', async () => {
    openScreen(<VerifyView />);
    press('verify-subject-certificate');
    await dropOn('certificate-choose', 'proof.json');
    await screen.findByTestId('certificate-report');
    expect(callsOf('check_certificate')).toHaveLength(1);

    await dropOn('verify-own-add', 'mine.pdf');
    expect(screen.getByTestId('verify-own-file-row').textContent).toContain('mine.pdf');
    expect(callsOf('check_certificate')).toHaveLength(1);
  });
});
