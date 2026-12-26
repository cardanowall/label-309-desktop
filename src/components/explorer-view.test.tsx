// @vitest-environment jsdom

// The records as they are listed and searched. That a search shows what there is now, and
// that nothing of a gateway stays after it was left, is what the user would not notice
// going wrong.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { RecordDetailFullDto_Serialize, RecordSummaryDto_Serialize } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));

import { ExplorerView } from './explorer-view';
import { PAGE_SIZE } from '../lib/paged-list';
import { useComposeStore } from '../stores/compose-store';
import {
  EMPTY_BROWSE_FILTER,
  MAX_RESULTS,
  MIN_PREFIX_HEX,
  useExplorerStore,
} from '../stores/explorer-store';
import { useRouteStore } from '../stores/route-store';
import { useVerifyStore } from '../stores/verify-store';
import { answer, callsOf, deferred, playCore, say } from '../test-support/core';
import { recordDetail } from '../test-support/record-detail';
import { menuOf, openMore, openScreen, rowIds, typeInto } from '../test-support/screen';

const ALICE = 'aa'.repeat(32);
const TX = 'ef'.repeat(32);

function summaryFor(
  txHash: string,
  overrides: Partial<RecordSummaryDto_Serialize> = {},
): RecordSummaryDto_Serialize {
  return {
    mirror_seq: '1000',
    tx_hash: txHash,
    sha256: 'cc'.repeat(32),
    network: 'mainnet',
    block_height: '100',
    block_time: '1700000000',
    has_enc: false,
    item_count: 1,
    signer_ed25519: null,
    num_confirmations: '6',
    ...overrides,
  };
}

const page = (...rows: RecordSummaryDto_Serialize[]) => ({ rows, has_more: false });

type Item = RecordDetailFullDto_Serialize['items'][number];

function fullFor(txHash: string, items?: Item[]): RecordDetailFullDto_Serialize {
  return {
    record: {
      v: '1',
      tx_hash: txHash,
      sha256: 'cc'.repeat(32),
      block_height: '100',
      block_time: '1700000000',
      num_confirmations: '6',
      supersedes_tx: null,
      crit: [],
      merkle: [],
    },
    signatures: [],
    items: items ?? [
      {
        item_idx: 0,
        hashes: [{ alg: 'sha2-256', digest_hex: 'ab'.repeat(32) }],
        uris: ['ar://example'],
        envelope: null,
      },
    ],
  };
}

const newRecords = (another_feed = false): void =>
  act(() => say('records-changed', { another_feed }));

beforeEach(() => {
  playCore({
    list_identities: () => [],
    list_identities_labeled: () => [],
    list_contacts: () => [],
    explorer_browse: () => page(summaryFor('tx-a'), summaryFor('tx-b')),
    explorer_record: () => null,
    content_hash_search: () => [],
    record_detail: ({ txHash }: { txHash: string }) => recordDetail(fullFor(txHash)),
  });
  useExplorerStore.setState(useExplorerStore.getInitialState());
  useRouteStore.setState({ ...useRouteStore.getInitialState(), route: 'explorer' });
  useVerifyStore.setState(useVerifyStore.getInitialState());
});
afterEach(cleanup);

const open = async (tx: string): Promise<HTMLElement> => {
  fireEvent.click(await screen.findByTestId(`explorer-row-${tx}`));
  return screen.findByTestId('explorer-detail');
};
const row = (tx: string): HTMLElement => screen.getByTestId(`explorer-row-${tx}`);

describe('browsing', () => {
  it('says who signed a record, by the name the user knows them by, and whether it is sealed', async () => {
    answer({
      list_contacts: () => [{ ed25519_pub: ALICE, label: 'Alice' }],
      explorer_browse: () =>
        page(
          summaryFor('tx-known', { signer_ed25519: ALICE, has_enc: true }),
          summaryFor('tx-other', { signer_ed25519: 'bb'.repeat(32) }),
          summaryFor('tx-nobody'),
        ),
    });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-known');
    await waitFor(() => expect(row('tx-known').textContent).toContain('Alice'));
    expect(row('tx-other').textContent).toContain('bbbbbbbb');
    expect(row('tx-nobody').querySelector('[data-fingerprint]')).toBeNull();
    expect(row('tx-known').dataset['sealed']).toBe('true');
    expect(row('tx-other').dataset['sealed']).toBe('false');
  });

  it('reads on below the last row, and has no limit to speak of', async () => {
    const all = Array.from({ length: PAGE_SIZE + 1 }, (_, i) => summaryFor(`tx-${i}`));
    answer({
      explorer_browse: ({ after }: { after: unknown }) =>
        after === null
          ? { rows: all.slice(0, PAGE_SIZE), has_more: true }
          : page(...all.slice(PAGE_SIZE)),
    });
    openScreen(<ExplorerView />);
    fireEvent.click(await screen.findByTestId('explorer-list-more'));
    await screen.findByTestId(`explorer-row-tx-${PAGE_SIZE}`);
    expect(screen.queryByTestId('explorer-list-more')).toBeNull();
    expect(screen.queryByTestId('explorer-cap-hint')).toBeNull();
  });

  it('is narrowed by what the form says once it is applied, and the line over the list ends that', async () => {
    openScreen(<ExplorerView />);
    await open('tx-a');
    fireEvent.click(screen.getByTestId('explorer-filter'));
    typeInto('explorer-filter-signer', ` ${ALICE.toUpperCase()} `);
    typeInto('explorer-filter-block-min', 'from 120');
    fireEvent.keyDown(screen.getByTestId('explorer-filter-files'), { key: 'Enter' });
    fireEvent.keyDown(screen.getByTestId('explorer-filter-files-sealed'), { key: 'Enter' });
    typeInto('explorer-filter-time-max', '2026-12-26');
    const asked = callsOf('explorer_browse').length;
    fireEvent.click(screen.getByTestId('explorer-filter-apply'));
    await waitFor(() => expect(callsOf('explorer_browse')).toHaveLength(asked + 1));
    expect(callsOf('explorer_browse').at(-1)).toMatchObject({
      filter: {
        ...EMPTY_BROWSE_FILTER,
        files: 'sealed',
        signer: ALICE,
        block_min: '120',
        // The day is over when its last second is.
        time_max: String(Date.parse('2026-12-26T23:59:59') / 1000),
      },
    });
    // The record that was open may not be among these.
    expect(screen.queryByTestId('explorer-detail')).toBeNull();

    fireEvent.click(screen.getByTestId('explorer-filtered-reset'));
    await waitFor(() =>
      expect(callsOf('explorer_browse').at(-1)).toMatchObject({ filter: EMPTY_BROWSE_FILTER }),
    );
    expect(screen.queryByTestId('explorer-filtered')).toBeNull();
  });

  it('keeps the open record when the filter is applied as it was', async () => {
    openScreen(<ExplorerView />);
    await open('tx-a');
    fireEvent.click(screen.getByTestId('explorer-filter'));
    fireEvent.click(screen.getByTestId('explorer-filter-apply'));
    expect(screen.getByTestId('explorer-detail')).toBeDefined();
  });

  it('says that it did not work, and asks the same again', async () => {
    let isBroken = true;
    answer({
      explorer_browse: () => {
        if (isBroken) throw { code: 'db-error', message: '' };
        return page(summaryFor('tx-a'));
      },
    });
    openScreen(<ExplorerView />);
    const retry = await screen.findByTestId('explorer-list-retry');
    expect(screen.queryByTestId('explorer-list-empty')).toBeNull();
    isBroken = false;
    fireEvent.click(retry);
    await screen.findByTestId('explorer-row-tx-a');
  });
});

describe('the search', () => {
  it('for the hash of a transaction opens its record', async () => {
    answer({ explorer_record: () => summaryFor(TX) });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', ` ${TX.toUpperCase()} `);
    await screen.findByTestId('explorer-detail');
    expect(rowIds()).toEqual([`explorer-row-${TX}`]);
    expect(callsOf('explorer_record')).toEqual([{ txHash: TX }]);
  });

  it('for the hash of a content, or its beginning, lists its records', async () => {
    answer({ content_hash_search: () => [summaryFor('tx-found')] });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    for (const [typed, isPrefix] of [
      [ALICE, false],
      ['ab'.repeat(MIN_PREFIX_HEX / 2), true],
    ] as const) {
      typeInto('explorer-search', typed);
      await waitFor(() => expect(rowIds()).toEqual(['explorer-row-tx-found']));
      expect(callsOf('content_hash_search').at(-1)).toEqual({ digest: typed, prefix: isPrefix });
      expect(screen.queryByTestId('explorer-detail')).toBeNull();
    }
  });

  it('asks nothing of the core for what is no hash, and says what can be searched for', async () => {
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    for (const typed of ['invoice', 'ab'.repeat(MIN_PREFIX_HEX / 2 - 1), `${TX}00`]) {
      typeInto('explorer-search', typed);
      expect(screen.getByTestId('explorer-unclear')).toBeDefined();
    }
    expect(callsOf('content_hash_search')).toEqual([]);
    expect(callsOf('explorer_record')).toEqual([]);
    // Without any text there is everything again.
    fireEvent.click(screen.getByTestId('explorer-search-clear'));
    await screen.findByTestId('explorer-row-tx-a');
  });

  it('for a file shows which digests were searched for', async () => {
    const file = { id: 'f-1', name: 'plan.pdf', size: '10' };
    answer({
      pick_files: () => [file],
      hash_file: () => ({
        sha256_hex: '12'.repeat(32),
        blake2b256_hex: '34'.repeat(32),
        size: '10',
      }),
      records_of_file: () => [summaryFor('tx-found')],
    });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    fireEvent.click(screen.getByTestId('explorer-choose-file'));
    await screen.findByTestId('explorer-row-tx-found');
    expect(callsOf('hash_file')).toMatchObject([{ file: 'f-1' }]);
    const ofFile = { sha2256: '12'.repeat(32), blake2b256: '34'.repeat(32) };
    expect(callsOf('records_of_file')).toEqual([ofFile]);
    expect(screen.getByTestId('explorer-file').textContent).toContain('plan.pdf');
    expect(screen.getByTestId('explorer-file-digests').textContent).toContain('12'.repeat(32));

    // A record of it that comes later is found as well, without reading the file again.
    answer({ records_of_file: () => [summaryFor('tx-later'), summaryFor('tx-found')] });
    newRecords();
    await screen.findByTestId('explorer-row-tx-later');
    expect(callsOf('hash_file')).toHaveLength(1);

    fireEvent.click(screen.getByTestId('explorer-file-reset'));
    await screen.findByTestId('explorer-row-tx-a');
    expect(screen.queryByTestId('explorer-file')).toBeNull();
  });

  it('says that there may be more than it shows', async () => {
    const most = Array.from({ length: MAX_RESULTS }, (_, i) => summaryFor(`tx-${i}`));
    answer({ content_hash_search: () => most });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', 'abababab');
    await screen.findByTestId('explorer-cap-hint');
    expect(screen.queryByTestId('explorer-list-more')).toBeNull();
  });

  it('shows the records there are now, and leaves the open one open', async () => {
    answer({ content_hash_search: () => [summaryFor('tx-one'), summaryFor('tx-two')] });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', 'abababab');
    await screen.findByTestId('explorer-row-tx-one');
    await open('tx-two');

    // Another one was published, and the block of the first is not on the chain any more.
    answer({ content_hash_search: () => [summaryFor('tx-new'), summaryFor('tx-two')] });
    newRecords();
    await waitFor(() => expect(rowIds()).toEqual(['explorer-row-tx-new', 'explorer-row-tx-two']));
    expect(row('tx-two').getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('explorer-search')).toHaveProperty('value', 'abababab');

    act(() => useExplorerStore.getState().selectRecord(null));
    answer({ content_hash_search: () => [summaryFor('tx-two')] });
    newRecords();
    await waitFor(() => expect(rowIds()).toEqual(['explorer-row-tx-two']));
    expect(useExplorerStore.getState().selectedTx).toBeNull();
  });

  it('shows new records as they come while browsing', async () => {
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    answer({ explorer_browse: () => page(summaryFor('tx-new'), summaryFor('tx-a')) });
    newRecords();
    await screen.findByTestId('explorer-row-tx-new');
  });

  it('takes nobody from a record that was opened while it ran', async () => {
    const found = deferred<RecordSummaryDto_Serialize>();
    answer({ explorer_record: () => found.promise });
    const { setSearch, selectRecord } = useExplorerStore.getState();
    const search = setSearch(TX);
    selectRecord('tx-open');
    found.resolve(summaryFor(TX));
    await search;
    expect(useExplorerStore.getState().results).toHaveLength(1);
    expect(useExplorerStore.getState().selectedTx).toBe('tx-open');
  });

  it('has the field that Find in the menu goes to, once', async () => {
    useRouteStore.getState().focusSearch();
    openScreen(<ExplorerView />);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('explorer-search')));
    expect(useRouteStore.getState().wantsSearch).toBe(false);
  });
});

describe('a hash there is no record of', () => {
  it('may still be on the chain, and is taken there to look', async () => {
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', TX);
    await screen.findByTestId('explorer-not-found');
    fireEvent.click(screen.getByTestId('explorer-not-found-verify'));
    expect(useVerifyStore.getState().record).toMatchObject({ tx: TX, online: true });
    expect(useRouteStore.getState().route).toBe('verify');
  });

  it('is found as soon as its block is read', async () => {
    let isRead = false;
    answer({ explorer_record: () => (isRead ? summaryFor(TX) : null) });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', TX);
    await screen.findByTestId('explorer-not-found');
    isRead = true;
    newRecords();
    await screen.findByTestId(`explorer-row-${TX}`);
    expect(screen.queryByTestId('explorer-not-found')).toBeNull();
  });

  it('is found when its block was read while the core was looking', async () => {
    const first = deferred<null>();
    let looks = 0;
    answer({
      explorer_record: () => {
        looks += 1;
        return looks === 1 ? first.promise : summaryFor(TX);
      },
    });
    openScreen(<ExplorerView />);
    await screen.findByTestId('explorer-row-tx-a');
    typeInto('explorer-search', TX);
    await waitFor(() => expect(looks).toBe(1));
    newRecords();
    newRecords();
    first.resolve(null);
    await screen.findByTestId(`explorer-row-${TX}`);
    expect(looks).toBe(2);
  });
});

describe('another gateway', () => {
  it('leaves nothing of the one before, whatever was being looked at', async () => {
    let gateway = 'one';
    answer({
      explorer_browse: () => page(summaryFor(`tx-${gateway}`)),
      content_hash_search: () => [summaryFor(`tx-${gateway}`)],
    });
    const stop = useExplorerStore.getState().followFeed();
    openScreen(<ExplorerView />);
    await open('tx-one');

    gateway = 'two';
    newRecords(true);
    expect(screen.queryByTestId('explorer-detail')).toBeNull();
    expect(screen.queryByTestId('explorer-row-tx-one')).toBeNull();
    await screen.findByTestId('explorer-row-tx-two');

    typeInto('explorer-search', 'abababab');
    await waitFor(() => expect(callsOf('content_hash_search')).toHaveLength(1));
    await screen.findByTestId('explorer-row-tx-two');
    newRecords(true);
    expect(screen.queryByTestId('explorer-row-tx-two')).toBeNull();
    expect(screen.getByTestId<HTMLInputElement>('explorer-search').value).toBe('');
    stop();
  });
});

describe('the record that is open', () => {
  const sealed = (item_idx: number, has_passphrase: boolean, opaque = false): Item => ({
    item_idx,
    hashes: [{ alg: 'sha2-256', digest_hex: 'ab'.repeat(32) }],
    uris: [],
    envelope: {
      scheme: '1',
      aead: 'chacha20poly1305',
      kem: has_passphrase ? null : 'x25519',
      nonce_hex: 'ab'.repeat(12),
      slot_count: has_passphrase ? '0' : '1',
      has_passphrase,
      opaque,
    },
  });

  it('offers a file to whoever has its passphrase, and sends the recipients of one to the Inbox', async () => {
    answer({
      record_detail: ({ txHash }: { txHash: string }) =>
        recordDetail(fullFor(txHash, [sealed(0, false), sealed(1, true)])),
    });
    openScreen(<ExplorerView />);
    const detail = await open('tx-a');
    expect(within(detail).getByTestId('record-item-open-passphrase-1')).toBeDefined();
    expect(within(detail).queryByTestId('record-item-open-passphrase-0')).toBeNull();
    expect(within(detail).getByTestId('explorer-sealed-note')).toBeDefined();
  });

  it('does not say who can open a file that is sealed in an unknown way', async () => {
    answer({
      record_detail: ({ txHash }: { txHash: string }) =>
        recordDetail(fullFor(txHash, [sealed(0, false, true)])),
    });
    openScreen(<ExplorerView />);
    const detail = await open('tx-a');
    expect(within(detail).getByTestId('record-item-0').dataset['kind']).toBe('unknown');
    expect(within(detail).queryByTestId('explorer-sealed-note')).toBeNull();
  });

  it('is walked through with the arrows', async () => {
    openScreen(<ExplorerView />);
    await open('tx-a');
    row('tx-a').focus();
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowDown' });
    await waitFor(() => expect(document.activeElement).toBe(row('tx-b')));
    expect(row('tx-b').getAttribute('aria-selected')).toBe('true');
    fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
    await screen.findByTestId('explorer-detail-empty');
  });

  it('can be verified, replaced and saved, from the bar and from the menu of its row', async () => {
    answer({
      export_record_cbor: () => ({ written: false, path_basename: null, bytes_written: '0' }),
    });
    openScreen(<ExplorerView />);
    await open('tx-a');
    expect(menuOf(row('tx-b'))).toEqual(['verify', 'supersede', 'save-bytes']);
    fireEvent.click(screen.getByTestId('menu-save-bytes'));
    // The user took the question of where to save it back, which is no news to them.
    await waitFor(() =>
      expect(callsOf('export_record_cbor')).toEqual([
        { of: { stored: { tx_hash: 'tx-b', sha256: 'cc'.repeat(32) } } },
      ]),
    );
    openMore();
    fireEvent.click(screen.getByTestId('action-save-bytes'));
    await waitFor(() => expect(callsOf('export_record_cbor')).toHaveLength(2));
    expect(screen.queryByTestId('toast')).toBeNull();

    const prefillSupersede = vi.spyOn(useComposeStore.getState(), 'prefillSupersede');
    fireEvent.click(screen.getByTestId('action-supersede'));
    expect(prefillSupersede).toHaveBeenCalledWith('tx-a');
    expect(useRouteStore.getState().route).toBe('compose');
  });
});
