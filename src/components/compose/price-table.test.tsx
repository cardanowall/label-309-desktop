// @vitest-environment jsdom

// What an offer costs, as the user reads it: every record with its own price when there are
// several, and a column that adds up to the total, digit for digit.

import { cleanup, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import type { OfferDto_Serialize } from '../../bindings';
import { useComposeStore } from '../../stores/compose-store';
import { renderWithIntl } from '../../test-support/intl';
import { offerDto } from '../../test-support/publishing';
import { PriceTable } from './price-table';

// An offer of records with these prices, each with what it is made of: network, storage
// and service.
function offerOf(...records: Array<[string, [string, string, string]]>): OfferDto_Serialize {
  const offer = offerDto(
    'offer-1',
    records.map(([price]) => price),
  );
  return {
    ...offer,
    records: offer.records.map((record, index) => {
      const [network_usd_micros, storage_usd_micros, service_usd_micros] = records[index]![1];
      return {
        ...record,
        breakdown: { network_usd_micros, storage_usd_micros, service_usd_micros },
      };
    }),
  };
}

const PARTS = ['network', 'storage', 'service'];
const text = (testId: string) => screen.getByTestId(testId).textContent;
const parts = (prefix: string) => PARTS.map((part) => text(`${prefix}-${part}`));

beforeEach(() => useComposeStore.getState().reset());
afterEach(cleanup);

describe('the price', () => {
  it('has a row for each record of a selection that takes several, under its encryption', () => {
    useComposeStore.setState({
      sealMode: 'people',
      recipients: [
        { id: 'r-pq', classical: null, pqc: 'age1pqc1example', added: [] },
        { id: 'r-cl', classical: 'age1example', pqc: null, added: [] },
      ],
    });
    renderWithIntl(
      <PriceTable
        offer={offerOf(
          ['1200000', ['200000', '900000', '100000']],
          ['300000', ['100000', '150000', '50000']],
        )}
      />,
    );
    expect(text('compose-quote-record-mlkem768x25519-amount')).toBe('$1.2000');
    expect(parts('quote-breakdown-mlkem768x25519')).toEqual(['$0.2000', '$0.9000', '$0.1000']);
    expect(text('compose-quote-record-x25519-amount')).toBe('$0.3000');
    expect(parts('quote-breakdown-x25519')).toEqual(['$0.1000', '$0.1500', '$0.0500']);
    expect(text('compose-confirm-total')).toBe('$1.5000');
  });

  it('adds up in the digits that are shown', () => {
    // Rounded one by one the parts would be $0.2120 of a total of $0.2121.
    renderWithIntl(<PriceTable offer={offerOf(['212147', ['170049', '30049', '12049']])} />);
    expect(parts('quote-breakdown')).toEqual(['$0.1701', '$0.0300', '$0.0120']);
    expect(text('compose-confirm-total')).toBe('$0.2121');
  });
});
