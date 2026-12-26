// @vitest-environment jsdom

// What this screen must never do is call a record good because the gateway says that it is
// confirmed. That is one thing, and that this device found the same bytes on the chain is
// another.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { RecordDetailFullDto_Serialize, SentDto_Serialize } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { SentView } from './sent-view';
import { PAGE_SIZE } from '../lib/paged-list';
import { useChangesStore } from '../stores/changes-store';
import { useComposeStore } from '../stores/compose-store';
import { useLockStore } from '../stores/lock-store';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { useSentStore } from '../stores/sent-store';
import { useVerifyStore } from '../stores/verify-store';
import { answer, callsOf, playCore, say } from '../test-support/core';
import { publicationDto, publishedDto } from '../test-support/publishing';
import { recordDetail } from '../test-support/record-detail';
import { chooseMore, menuOf, openMore, openScreen, rowIds, typeInto } from '../test-support/screen';

const TX_A = 'aa'.repeat(32);
const TX_B = 'bb'.repeat(32);

// One published from this device, which is confirmed and was not compared yet.
function sentFor(poeId: string, overrides: Partial<SentDto_Serialize> = {}): SentDto_Serialize {
  return {
    place: { source: 'local', sent_at: '1700000000', poe_id: poeId },
    row_id: poeId,
    source: 'local',
    poe_id: poeId,
    tx_hash: TX_A,
    network: 'mainnet',
    identity_id: 'id-1',
    status: 'confirmed',
    audience: 'everyone',
    signed: false,
    item_count: 1,
    recipient_count: 0,
    contacts: [],
    sent_at: '1700000000',
    block_time: '1700000000',
    confirmed_at: '1700000100',
    failure_code: null,
    supersedes_tx: null,
    record_sha256: 'cc'.repeat(32),
    verified_signer_ed25519: null,
    chain_verified: null,
    chain_verified_at: null,
    chain_mismatch: null,
    ...overrides,
  };
}

const compared = (poeId: string, overrides: Partial<SentDto_Serialize> = {}): SentDto_Serialize =>
  sentFor(poeId, { chain_verified: true, chain_verified_at: '1700000200', ...overrides });

// One that an identity of the user signed elsewhere, and that was found on the chain.
function foundFor(txHash: string): SentDto_Serialize {
  return sentFor('', {
    place: { source: 'derived', sent_at: '1700000050', mirror_seq: '7' },
    row_id: `chain:${txHash}`,
    source: 'derived',
    poe_id: null,
    tx_hash: txHash,
    signed: true,
    confirmed_at: null,
    verified_signer_ed25519: 'dd'.repeat(32),
  });
}

const page = (...rows: SentDto_Serialize[]) => ({ rows, has_more: false });

function fullFor(
  txHash: string,
  record: Partial<RecordDetailFullDto_Serialize['record']> = {},
): RecordDetailFullDto_Serialize {
  return {
    record: {
      v: '1',
      tx_hash: txHash,
      sha256: 'cc'.repeat(32),
      block_height: '100',
      block_time: '1700000050',
      num_confirmations: '6',
      supersedes_tx: null,
      crit: [],
      merkle: [],
      ...record,
    },
    signatures: [
      {
        signer_ed25519: 'dd'.repeat(32),
        signer_type: 'in-signature-kid',
        alg: 'EdDSA',
        verdict: 'valid',
      },
    ],
    items: [
      {
        item_idx: 0,
        hashes: [{ alg: 'sha2-256', digest_hex: 'ab'.repeat(32) }],
        uris: ['ar://' + 'a'.repeat(43)],
        envelope: null,
      },
    ],
  };
}

const refused = (code: string) => (): never => {
  throw { code, message: 'x' };
};

beforeEach(() => {
  // The gateway has every publication in its block already, unless a test says otherwise.
  playCore({
    list_identities: () => [],
    list_identities_labeled: () => [],
    list_contacts: () => [],
    record_detail: ({ txHash }: { txHash: string }) => recordDetail(fullFor(txHash)),
  });
  useSentStore.setState(useSentStore.getInitialState());
  usePublicationsStore.setState({ unfinished: [], ended: {} });
  useRouteStore.setState(useRouteStore.getInitialState());
  useVerifyStore.setState(useVerifyStore.getInitialState());
  useLockStore.setState(useLockStore.getInitialState());
});
afterEach(cleanup);

const open = async (rowId: string): Promise<HTMLElement> => {
  fireEvent.click(await screen.findByTestId(`sent-row-${rowId}`));
  return screen.findByTestId('sent-detail');
};
const stateOf = (rowId: string): string | undefined =>
  within(screen.getByTestId(`sent-row-${rowId}`)).getByTestId('row-state').dataset['state'];
const verdict = (): string | undefined => screen.getByTestId('sent-compared').dataset['verdict'];
// The publications that were compared with the chain.
const asked = (): string[] =>
  (callsOf('verify_sent_chain') as { poeId: string }[]).map(({ poeId }) => poeId);

describe('how far a record is', () => {
  it('is said of every row, and only what this device has checked is called verified', async () => {
    answer({
      list_sent: () =>
        page(
          sentFor('sending', { status: 'submitting', tx_hash: null }),
          sentFor('waiting', { status: 'confirming' }),
          sentFor('told'),
          compared('checked'),
          compared('other', { chain_verified: false }),
          sentFor('failed', { status: 'failed' }),
          compared('there', { status: 'failed' }),
          foundFor(TX_B),
        ),
    });
    openScreen(<SentView />);
    await screen.findByTestId('sent-row-told');
    expect(
      ['sending', 'waiting', 'told', 'checked', 'other', 'failed', 'there', `chain:${TX_B}`].map(
        stateOf,
      ),
    ).toEqual([
      'submitting',
      'confirming',
      'confirmed',
      'verified',
      'mismatch',
      'failed',
      // What the gateway says of its end is not what the chain has.
      'verified',
      // The gateway has it, and only its signature was checked here.
      'confirmed',
    ]);
  });

  it('is followed until it is confirmed, and then the open one is compared', async () => {
    let status = 'confirming';
    answer({
      list_sent: () => page(sentFor('one', { status }), sentFor('two', { status })),
      verify_sent_chain: refused('verify-unavailable'),
    });
    openScreen(<SentView />);
    await open('one');
    expect(stateOf('one')).toBe('confirming');
    expect(asked()).toEqual([]);

    status = 'confirmed';
    say('sent-lifecycle-changed', { poe_id: 'one', status, tx_hash: TX_A });
    await waitFor(() => expect(stateOf('one')).toBe('confirmed'));
    await waitFor(() => expect(asked()).toEqual(['one']));
  });

  it('says of one that was not published that it proves nothing, and offers no comparison', async () => {
    answer({
      list_sent: () =>
        page(sentFor('failed', { status: 'failed', tx_hash: null, failure_code: 'SUBMISSION' })),
    });
    openScreen(<SentView />);
    const detail = await open('failed');
    expect(within(detail).getByTestId('sent-failure').getAttribute('role')).toBe('alert');
    expect(within(detail).queryByTestId('sent-compared')).toBeNull();
    expect(screen.queryByTestId('more-actions')).toBeNull();
    fireEvent.click(within(detail).getByTestId('record-technical'));
    expect(within(detail).getByTestId('sent-failure-code').textContent).toBe('SUBMISSION');
  });
});

describe('the comparison with the chain', () => {
  it('is made once when a confirmed record is opened, and says that it is the same', async () => {
    let row = sentFor('one');
    answer({
      list_sent: () => page(row, sentFor('two')),
      verify_sent_chain: () => (row = compared('one')),
    });
    openScreen(<SentView />);
    await screen.findByTestId('sent-row-one');
    expect(asked()).toEqual([]);
    await open('one');
    await waitFor(() => expect(verdict()).toBe('same'));
    expect(asked()).toEqual(['one']);
  });

  it('says when the chain has something else, and why', async () => {
    let row = sentFor('one');
    answer({
      list_sent: () => page(row),
      verify_sent_chain: () =>
        (row = compared('one', { chain_verified: false, chain_mismatch: 'other-record' })),
    });
    openScreen(<SentView />);
    await open('one');
    await waitFor(() => expect(verdict()).toBe('different'));
    expect(within(screen.getByTestId('sent-compared')).getByRole('alert')).toBeDefined();
    fireEvent.click(screen.getByTestId('record-technical'));
    expect(screen.getByTestId('sent-mismatch-reason').textContent).toBe('other-record');
  });

  it('knows nothing of the record without an answer, and is made again when asked or opened', async () => {
    answer({
      list_sent: () => page(sentFor('one'), compared('two')),
      verify_sent_chain: refused('verify-unavailable'),
    });
    openScreen(<SentView />);
    await open('one');
    await waitFor(() => expect(asked()).toHaveLength(1));
    const again = (): HTMLButtonElement => screen.getByTestId<HTMLButtonElement>('sent-compare');
    await waitFor(() => expect(again().disabled).toBe(false));
    expect(verdict()).toBe('unknown');
    fireEvent.click(again());
    await waitFor(() => expect(asked()).toHaveLength(2));

    await open('two');
    await open('one');
    await waitFor(() => expect(asked()).toHaveLength(3));
  });

  it('is not offered where this device has nothing to compare', async () => {
    answer({
      list_sent: () => page(sentFor('one')),
      verify_sent_chain: refused('no-local-bytes'),
    });
    openScreen(<SentView />);
    await open('one');
    await waitFor(() => expect(asked()).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId('sent-compare')).toBeNull());
    expect(verdict()).toBe('unknown');
  });

  it('is given up when another record is opened, and when the screen is left', async () => {
    answer({
      list_sent: () => page(sentFor('one'), compared('two'), sentFor('three')),
      verify_sent_chain: () => new Promise(() => undefined),
    });
    const ids = (command: string): string[] =>
      (callsOf(command) as { downloadId: string }[]).map(({ downloadId }) => downloadId);
    const { unmount } = openScreen(<SentView />);
    await open('one');
    await waitFor(() => expect(ids('verify_sent_chain')).toHaveLength(1));
    expect(ids('cancel_download')).toEqual([]);
    await open('two');
    await waitFor(() => expect(ids('cancel_download')).toEqual(ids('verify_sent_chain')));

    await open('three');
    await waitFor(() => expect(asked()).toEqual(['one', 'three']));
    unmount();
    await waitFor(() => expect(ids('cancel_download')).toEqual(ids('verify_sent_chain')));
  });

  it('is made once, however often the list is read meanwhile', async () => {
    answer({
      list_sent: () => page(sentFor('one')),
      verify_sent_chain: refused('verify-unavailable'),
    });
    openScreen(<SentView />);
    await open('one');
    await waitFor(() => expect(asked()).toHaveLength(1));
    for (let change = 0; change < 2; change += 1) {
      const before = callsOf('list_sent').length;
      say('records-changed', { another_feed: false });
      await waitFor(() => expect(callsOf('list_sent').length).toBeGreaterThan(before));
    }
    expect(asked()).toHaveLength(1);
  });

  it('is not made of a record from elsewhere, whose signature was checked instead', async () => {
    answer({ list_sent: () => page(foundFor(TX_B)) });
    openScreen(<SentView />);
    const detail = await open(`chain:${TX_B}`);
    await waitFor(() =>
      expect(within(detail).getByTestId('signature-verdict').dataset['verdict']).toBe('valid'),
    );
    expect(within(detail).getByTestId('sent-found-note')).toBeDefined();
    expect(within(detail).queryByTestId('sent-compared')).toBeNull();
    expect(asked()).toEqual([]);
  });
});

describe('one that the gateway calls failed', () => {
  it('is looked for on the chain, and is not to be published again when it is there', async () => {
    let row = sentFor('one', { status: 'failed' });
    answer({
      list_sent: () => page(row),
      verify_sent_chain: () => (row = compared('one', { status: 'failed' })),
    });
    openScreen(<SentView />);
    const detail = await open('one');
    await waitFor(() => expect(verdict()).toBe('same'));
    expect(asked()).toEqual(['one']);
    expect(within(detail).getByTestId('sent-failed-but-there')).toBeDefined();
    expect(within(detail).queryByTestId('sent-failure')).toBeNull();
  });
});

describe('one whose transaction is not final', () => {
  it('is compared again with every block while it is open, without a word meanwhile', async () => {
    let row = sentFor('one');
    let isFinal = false;
    answer({
      list_sent: () => page(row, compared('two')),
      verify_sent_chain: () => {
        if (!isFinal) throw { code: 'not-confirmed-yet', message: '' };
        return (row = compared('one'));
      },
    });
    openScreen(<SentView />);
    const block = (): void =>
      act(() => {
        useChangesStore.setState(({ records }) => ({ records: records + 1 }));
      });
    await open('one');
    await waitFor(() => expect(asked()).toHaveLength(1));
    await waitFor(() => expect(verdict()).toBe('unknown'));
    block();
    await waitFor(() => expect(asked()).toHaveLength(2));
    expect(screen.getByTestId<HTMLButtonElement>('sent-compare').disabled).toBe(false);
    isFinal = true;
    block();
    await waitFor(() => expect(verdict()).toBe('same'));
    expect(asked()).toHaveLength(3);
    block();
    await act(async () => undefined);
    expect(asked()).toHaveLength(3);
  });
});

describe('the list', () => {
  it('has what is not finished above the records, and shows the one that is chosen', async () => {
    answer({ list_sent: () => page(compared('one'), compared('two')) });
    usePublicationsStore.setState({
      unfinished: [publicationDto('a', { state: 'running' }), publicationDto('b')],
    });
    openScreen(<SentView />);
    const record = await screen.findByTestId('sent-row-one');
    const shown = (): string | undefined =>
      screen.queryByTestId('unfinished-publication')?.dataset['state'];
    fireEvent.click(screen.getByTestId('unfinished-row-b'));
    expect(shown()).toBe('stopped');
    // One thing is open at a time.
    fireEvent.click(record);
    expect(shown()).toBeUndefined();
    fireEvent.click(screen.getByTestId('unfinished-row-a'));
    expect(shown()).toBe('running');
    expect(record.getAttribute('aria-selected')).toBe('false');

    act(() => usePublicationsStore.setState({ unfinished: [] }));
    expect(screen.queryByTestId('unfinished-list')).toBeNull();
    expect(shown()).toBeUndefined();
    // It stays open as what it has become, until the user opens something else.
    act(() => usePublicationsStore.setState({ ended: { a: [publishedDto('one')] } }));
    expect(record.getAttribute('aria-selected')).toBe('true');
    fireEvent.click(screen.getByTestId('sent-row-two'));
    expect(record.getAttribute('aria-selected')).toBe('false');
  });

  it('gets a record signed elsewhere as soon as it is read from the gateway', async () => {
    let found: SentDto_Serialize[] = [];
    answer({ list_sent: () => page(...found, compared('one')) });
    openScreen(<SentView />);
    await screen.findByTestId('sent-row-one');
    found = [foundFor(TX_B)];
    say('records-changed', { another_feed: false });
    await screen.findByTestId(`sent-row-chain:${TX_B}`);
  });

  it('keeps the order of the core, and reads on where a page ends', async () => {
    const first = Array.from({ length: PAGE_SIZE }, (_, i) => compared(`p${i}`));
    answer({
      list_sent: ({ after }: { after: unknown }) =>
        after === null ? { rows: first, has_more: true } : page(foundFor(TX_B)),
    });
    openScreen(<SentView />);
    fireEvent.click(await screen.findByTestId('sent-list-more'));
    await screen.findByTestId(`sent-row-chain:${TX_B}`);
    expect(rowIds().slice(-2)).toEqual([`sent-row-p${PAGE_SIZE - 1}`, `sent-row-chain:${TX_B}`]);
    expect(callsOf('list_sent').at(-1)).toEqual({
      filter: { search: '', identity_ids: [] },
      open: null,
      after: first.at(-1)?.place,
      limit: PAGE_SIZE,
    });
    expect(screen.queryByTestId('sent-list-more')).toBeNull();
  });

  it('is searched by the core, which is told whose names are meant', async () => {
    answer({
      list_identities: () => [
        { identity_id: 'work', ed25519_pub: '11'.repeat(32) },
        { identity_id: 'home', ed25519_pub: '22'.repeat(32) },
      ],
      list_identities_labeled: () => [
        { identity_id: 'work', label: 'Office' },
        { identity_id: 'home', label: 'Private' },
      ],
      list_sent: ({ filter }: { filter: { search: string } }) =>
        filter.search === '' ? page(compared('one'), compared('two')) : page(compared('two')),
    });
    usePublicationsStore.setState({ unfinished: [publicationDto('a')] });
    useLockStore.setState({ unlocked: true });
    openScreen(<SentView />);
    await screen.findByTestId('sent-row-one');
    await waitFor(() => expect(callsOf('list_identities_labeled')).not.toEqual([]));

    typeInto('sent-search', 'offi');
    await waitFor(() => expect(rowIds()).toEqual(['sent-row-two']));
    await waitFor(() =>
      expect(callsOf('list_sent').at(-1)).toMatchObject({
        filter: { search: 'offi', identity_ids: ['work'] },
      }),
    );
    // What is not published yet is not among what is searched.
    expect(screen.queryByTestId('unfinished-list')).toBeNull();
  });

  it('says that nothing was found, and not that nothing was ever published', async () => {
    answer({
      list_sent: ({ filter }: { filter: { search: string } }) =>
        filter.search === '' ? page(compared('one')) : page(),
    });
    openScreen(<SentView />);
    await screen.findByTestId('sent-row-one');
    typeInto('sent-search', 'zzz');
    const notFound = (await screen.findByTestId('sent-list-empty')).textContent;
    typeInto('sent-search', '');
    await screen.findByTestId('sent-row-one');
    answer({ list_sent: () => page() });
    say('records-changed', { another_feed: false });
    expect((await screen.findByTestId('sent-list-empty')).textContent).not.toBe(notFound);
  });
});

describe('the record that is open', () => {
  it('shows its files, and everything else that is in it when asked', async () => {
    answer({
      list_sent: () => page(compared('one', { recipient_count: 3, contacts: ['Ada', 'Mei'] })),
    });
    openScreen(<SentView />);
    const detail = await open('one');
    await within(detail).findByTestId('record-item-0');
    expect(within(detail).getByTestId('sent-recipients').textContent).toContain('Ada, Mei');
    expect(within(detail).queryByTestId('record-meta')).toBeNull();
    fireEvent.click(within(detail).getByTestId('record-technical'));
    for (const part of ['record-meta', 'record-signatures', 'record-item-0-hash-sha2-256']) {
      expect(within(detail).getByTestId(part)).toBeDefined();
    }
    expect(within(detail).getByTestId('sent-poe-id').textContent).toBe('one');
  });

  it('is there without its files until the gateway has its block', async () => {
    let isRead = false;
    answer({
      list_sent: () => page(compared('one')),
      record_detail: () => (isRead ? recordDetail(fullFor(TX_A)) : null),
    });
    openScreen(<SentView />);
    const detail = await open('one');
    await waitFor(() => expect(callsOf('record_detail')).not.toEqual([]));
    expect(within(detail).queryByTestId('record-files')).toBeNull();
    isRead = true;
    say('records-changed', { another_feed: false });
    await within(detail).findByTestId('record-files');
  });

  it('is not shown when the gateway gives another one than was published', async () => {
    answer({
      list_sent: () => page(compared('one')),
      record_detail: () => recordDetail(fullFor(TX_A, { sha256: 'ee'.repeat(32) })),
    });
    openScreen(<SentView />);
    const detail = await open('one');
    await within(detail).findByTestId('sent-record-error');
    expect(within(detail).queryByTestId('record-files')).toBeNull();
  });

  it('says that it could not be read, and keeps what is known of the publication', async () => {
    answer({ list_sent: () => page(compared('one')), record_detail: refused('db-error') });
    openScreen(<SentView />);
    await open('one');
    const failure = await screen.findByTestId('sent-record-error', {}, { timeout: 3000 });
    expect(failure.getAttribute('role')).toBe('alert');
    expect(verdict()).toBe('same');
  });

  it('offers a certificate for the leaves of a batch published from here, and for nothing else', async () => {
    const merkle = [{ alg: 'rfc9162-sha256', root_hex: 'aa'.repeat(32), leaf_count: '4' }];
    answer({
      list_sent: () => page(compared('one'), compared('batch', { tx_hash: TX_B })),
      record_detail: ({ txHash }: { txHash: string }) =>
        recordDetail(fullFor(txHash, txHash === TX_B ? { merkle } : {})),
    });
    openScreen(<SentView />);
    await open('one');
    await screen.findByTestId('record-files');
    expect(screen.queryByTestId('certificate-build-open')).toBeNull();
    await open('batch');
    expect(await screen.findByTestId('certificate-build-open')).toBeDefined();
  });
});

describe('what can be done with a record', () => {
  beforeEach(() => answer({ list_sent: () => page(compared('one')) }));

  it('is the same in the bar and in the menu of its row', async () => {
    openScreen(<SentView />);
    await open('one');
    openMore();
    const inBar = [...document.querySelectorAll('[data-testid^="action-"]')].map((one) =>
      one.getAttribute('data-testid')!.replace('action-', ''),
    );
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    expect(menuOf(screen.getByTestId('sent-row-one'))).toEqual(inBar);
  });

  it('begins one that replaces it', async () => {
    const prefillSupersede = vi.spyOn(useComposeStore.getState(), 'prefillSupersede');
    openScreen(<SentView />);
    await open('one');
    fireEvent.click(screen.getByTestId('action-supersede'));
    expect(prefillSupersede).toHaveBeenCalledWith(TX_A);
    expect(useRouteStore.getState().route).toBe('compose');
  });

  it('checks it against public sources', async () => {
    openScreen(<SentView />);
    await open('one');
    fireEvent.click(screen.getByTestId('action-verify'));
    expect(useRouteStore.getState().route).toBe('verify');
  });

  it('saves its bytes, and says under which name, or that it did not work', async () => {
    answer({
      export_record_cbor: () => ({
        written: true,
        path_basename: 'rec.cbor',
        bytes_written: '128',
      }),
    });
    openScreen(<SentView />);
    await open('one');
    chooseMore('save-bytes');
    const saved = await screen.findByTestId('toast');
    expect(saved.dataset['tone']).toBe('done');
    expect(saved.textContent).toContain('rec.cbor');
    // It is on this device, whatever the gateway has.
    expect(callsOf('export_record_cbor')).toEqual([{ of: { sent: 'one' } }]);

    answer({ export_record_cbor: refused('record-not-stored') });
    chooseMore('save-bytes');
    await waitFor(() =>
      expect(screen.getAllByTestId('toast').at(-1)?.dataset['tone']).toBe('problem'),
    );
  });
});
