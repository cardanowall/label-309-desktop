// @vitest-environment jsdom

// What the record will be on the chain: the hashes of its files, its shape, which for a
// mixed selection is that of its largest record, and its size against what fits.

import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import type { AttachedFile } from '../../stores/attached-files';
import { useComposeStore } from '../../stores/compose-store';
import { renderWithIntl } from '../../test-support/intl';
import { chosen, offerDto, quoteDto } from '../../test-support/publishing';
import { TechnicalData } from './technical-data';

const FILE: AttachedFile = {
  ...chosen('a.bin'),
  reading: 1,
  size: '1024',
  status: 'done',
  sha256Hex: 'a'.repeat(64),
  blake2b256Hex: 'b'.repeat(64),
};

const PQC = { id: 'r-1', classical: null, pqc: 'age1pqc1recipient', added: [] };
const CLASSICAL = ['r-2', 'r-3'].map((id) => ({
  id,
  classical: `age1${id}`,
  pqc: null,
  added: [],
}));

function open(): void {
  renderWithIntl(<TechnicalData />);
  fireEvent.click(screen.getByTestId('compose-technical'));
}

const shape = () => screen.getByTestId('compose-preview-schematic').textContent;
const gauge = () => {
  const bar = screen.getByRole('progressbar');
  return [bar.getAttribute('aria-valuenow'), bar.getAttribute('data-over-limit')];
};

beforeEach(() => useComposeStore.getState().reset());
afterEach(cleanup);

describe('the technical data', () => {
  it('are there when there is something to publish', () => {
    renderWithIntl(<TechnicalData />);
    expect(screen.queryByTestId('compose-technical')).toBeNull();
    act(() => useComposeStore.setState({ files: [FILE] }));
    expect(screen.queryByTestId('compose-technical')).not.toBeNull();
  });

  it('have both hashes of each file, whole', () => {
    useComposeStore.setState({ files: [FILE, { ...FILE, id: 2, status: 'hashing' }] });
    open();
    const hashes = screen.getByTestId('compose-file-hashes');
    expect(hashes.querySelectorAll('li')).toHaveLength(1);
    // They are shortened on the screen, and whole for the pointer and the clipboard.
    for (const digest of ['a', 'b']) {
      expect(hashes.querySelector(`[title="${digest.repeat(64)}"]`)).not.toBeNull();
    }
  });

  it('describe one record of a mixed selection: the largest', () => {
    useComposeStore.setState({
      files: [FILE],
      sealMode: 'people',
      sealToSelf: true,
      recipients: [PQC, ...CLASSICAL],
    });
    open();
    // As long as the sizes are not known, that with the most recipients. The author's own
    // copy takes a slot in each.
    expect(shape()).toContain('enc.kem: "x25519"');
    expect(shape()).toContain('enc.slots: 3');

    act(() =>
      useComposeStore.setState({
        offer: {
          ...offerDto('offer-1', ['1', '1']),
          records: [quoteDto({ record_bytes: '5000' }), quoteDto({ record_bytes: '1000' })],
        },
        quoteStatus: 'ready',
      }),
    );
    expect(shape()).toContain('enc.kem: "mlkem768x25519"');
    expect(shape()).toContain('enc.slots: 2');
  });

  it('tell how much of a transaction the record takes, once the core has told its size', () => {
    useComposeStore.setState({ files: [FILE] });
    open();
    expect(screen.queryByRole('progressbar')).toBeNull();

    const offer = offerDto('offer-1', ['1'], { record_bytes: '7000' });
    act(() => useComposeStore.setState({ offer, quoteStatus: 'ready' }));
    expect(gauge()).toEqual(['50', 'false']);

    // One that does not fit has no price, and no size.
    act(() =>
      useComposeStore.setState({
        offer: null,
        quoteStatus: 'error',
        quoteError: 'record-too-large',
      }),
    );
    expect(gauge()).toEqual(['100', 'true']);

    act(() => useComposeStore.setState({ quoteError: 'mixed-kem' }));
    expect(screen.queryByRole('progressbar')).toBeNull();
  });
});
