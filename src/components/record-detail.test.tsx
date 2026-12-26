// @vitest-environment jsdom

// What a record says of itself must be said as it is: a bad signature is not hidden by a
// good one, what cannot be read is not guessed, and a recipient is only a number.

import { cleanup, fireEvent, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import type {
  EnvelopeDto_Serialize,
  ItemDetailDto_Serialize,
  RecordDetailFullDto_Serialize,
  RecordSignatureDto_Serialize,
} from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { RecordFiles, RecordTechnics, SignatureVerdictOf } from './record-detail';
import { formatBlockTime } from '../lib/block-time';
import { renderWithIntl } from '../test-support/intl';
import { recordDetail } from '../test-support/record-detail';

afterEach(cleanup);

const KEY = 'ab'.repeat(32);

function signature(
  verdict: string,
  overrides: Partial<RecordSignatureDto_Serialize> = {},
): RecordSignatureDto_Serialize {
  return {
    signer_ed25519: KEY,
    signer_type: 'in-signature-kid',
    alg: 'EdDSA',
    verdict,
    ...overrides,
  } as RecordSignatureDto_Serialize;
}

function envelope(overrides: Partial<EnvelopeDto_Serialize> = {}): EnvelopeDto_Serialize {
  return {
    scheme: '1',
    aead: 'chacha20poly1305',
    kem: 'x25519',
    nonce_hex: 'ab'.repeat(12),
    slot_count: '2',
    has_passphrase: false,
    opaque: false,
    ...overrides,
  };
}

function item(
  item_idx: number,
  overrides: Partial<ItemDetailDto_Serialize> = {},
): ItemDetailDto_Serialize {
  return {
    item_idx,
    hashes: [{ alg: 'sha2-256', digest_hex: 'cd'.repeat(32) }],
    uris: ['ar://example'],
    envelope: null,
    ...overrides,
  };
}

function record(
  items: ItemDetailDto_Serialize[],
  overrides: Partial<RecordDetailFullDto_Serialize['record']> = {},
  signatures: RecordSignatureDto_Serialize[] = [],
): RecordDetailFullDto_Serialize {
  return {
    record: {
      v: '1',
      tx_hash: KEY,
      sha256: 'cc'.repeat(32),
      block_height: '100',
      block_time: '1700000000',
      num_confirmations: '6',
      supersedes_tx: null,
      crit: [],
      merkle: [],
      ...overrides,
    },
    signatures,
    items,
  };
}

const technics = (full: RecordDetailFullDto_Serialize): void => {
  renderWithIntl(<RecordTechnics record={recordDetail(full)} />);
  fireEvent.click(screen.getByTestId('record-technical'));
};

describe('the signatures in one word', () => {
  it('are as good as the worst of them', () => {
    for (const [verdicts, said] of [
      [['valid'], 'valid'],
      [['valid', 'invalid'], 'invalid'],
      [['valid', 'unsupported'], 'unsupported'],
      [['unresolved', 'valid'], 'unresolved'],
      // One that this version does not know is no good one.
      [['valid', 'from-the-future'], 'invalid'],
      [[], 'unsigned'],
    ] as const) {
      renderWithIntl(<SignatureVerdictOf signatures={verdicts.map((one) => signature(one))} />);
      expect(screen.getByTestId('signature-verdict').dataset['verdict']).toBe(said);
      cleanup();
    }
  });
});

describe('the files', () => {
  it('are told apart by who can read them, and a hash alone is shown as it is', () => {
    const full = record([
      item(0),
      item(1, { envelope: envelope() }),
      item(2, { envelope: envelope({ has_passphrase: true, slot_count: '0' }) }),
      item(3, { uris: [] }),
    ]);
    renderWithIntl(<RecordFiles record={full} renderAction={() => null} />);
    const kinds = [0, 1, 2, 3].map(
      (index) => screen.getByTestId(`record-item-${index}`).dataset['kind'],
    );
    expect(kinds).toEqual(['public', 'sealed', 'passphrase', 'hashOnly']);
    expect(screen.getByTestId('record-item-3-hash-sha2-256')).toBeDefined();
    expect(screen.queryByTestId('record-item-0-hash-sha2-256')).toBeNull();
  });

  it('have the batches of leaves among them, with their number', () => {
    const merkle = [{ alg: 'rfc9162-sha256', root_hex: 'aa'.repeat(32), leaf_count: '1200' }];
    renderWithIntl(
      <RecordFiles
        record={record([], { merkle })}
        renderAction={() => null}
        batchAction={({ root_hex }) => <button type="button">{root_hex.slice(0, 4)}</button>}
      />,
    );
    const batch = screen.getByTestId('record-batch');
    expect(batch.textContent).toContain('1,200');
    expect(within(batch).getByRole('button').textContent).toBe('aaaa');
  });
});

describe('the technical details', () => {
  it('date the record by its block', () => {
    technics(record([item(0)]));
    expect(screen.getByTestId('record-meta-time').textContent).toBe(
      formatBlockTime('1700000000', 'en'),
    );
  });

  it('say which key exchange holds against a quantum computer, and only how many recipients there are', () => {
    technics(
      record([
        item(0, { envelope: envelope({ kem: 'mlkem768x25519' }) }),
        item(1, { envelope: envelope() }),
      ]),
    );
    expect(screen.getByTestId('record-item-0-envelope').dataset['pq']).toBe('true');
    expect(screen.getByTestId('record-item-0-pq-badge')).toBeDefined();
    expect(screen.getByTestId('record-item-1-envelope').dataset['pq']).toBe('false');
    expect(screen.queryByTestId('record-item-1-pq-badge')).toBeNull();
    expect(screen.getByTestId('record-item-0-slot-count').textContent).toContain('2');
  });

  it('do not make up what is in an envelope that this version cannot read', () => {
    technics(record([item(0, { envelope: envelope({ opaque: true }) })]));
    expect(screen.getByTestId('record-item-0-envelope').dataset['opaque']).toBe('true');
    expect(screen.queryByTestId('record-item-0-aead')).toBeNull();
  });

  it('have every signature with its own verdict', () => {
    technics(record([item(0)], {}, [signature('valid'), signature('invalid')]));
    const verdicts = [0, 1].map(
      (index) => screen.getByTestId(`record-signature-${index}`).dataset['verdict'],
    );
    expect(verdicts).toEqual(['valid', 'invalid']);
  });
});
