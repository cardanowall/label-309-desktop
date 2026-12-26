// Files, prices and publications as the core tells of them.

import type {
  ChosenFileDto,
  OfferDto_Serialize,
  PublicationDto_Serialize,
  PublicationOverviewDto,
  PublishedDto_Serialize,
  PublishProgressChanged,
  QuoteDto_Serialize,
} from '../bindings';

const names: string[] = [];

// The file of this name, which has the same number each time.
export function chosen(name: string): ChosenFileDto {
  if (!names.includes(name)) names.push(name);
  return { id: names.indexOf(name) + 1, name, folder: '/home/ada' };
}

// What the core says of the files with these numbers.
export function chosenBefore(ids: readonly number[]): ChosenFileDto[] {
  return ids.map((id) => chosen(names[id - 1]!));
}

export function quoteDto(overrides: Partial<QuoteDto_Serialize> = {}): QuoteDto_Serialize {
  return {
    price_usd_micros: '120000',
    record_bytes: '512',
    recipient_count: '0',
    file_bytes_total: '0',
    breakdown: null,
    ...overrides,
  };
}

// An offer for records that cost this much each.
export function offerDto(
  id: string,
  prices: readonly string[] = ['120000'],
  overrides: Partial<QuoteDto_Serialize> = {},
): OfferDto_Serialize {
  const total = prices.reduce((sum, price) => sum + BigInt(price), 0n);
  return {
    id,
    lasts_secs: 15 * 60,
    gateway: 'My gateway',
    network: 'mainnet',
    records: prices.map((price_usd_micros) => quoteDto({ price_usd_micros, ...overrides })),
    price_usd_micros: total.toString(),
    at_most_usd_micros: ((total * 105n) / 100n).toString(),
    published_before: null,
  };
}

export function publishedDto(
  poe_id: string,
  overrides: Partial<PublishedDto_Serialize> = {},
): PublishedDto_Serialize {
  return {
    poe_id,
    status: 'submitting',
    tx_hash: null,
    cost_usd_micros: '120000',
    ...overrides,
  };
}

export function overviewDto(
  overrides: Partial<PublicationOverviewDto> = {},
): PublicationOverviewDto {
  return {
    records: 1,
    records_done: 0,
    records_failed: 0,
    files: ['report.pdf'],
    missing_files: [],
    leaf_count: '0',
    is_sealed: false,
    is_unanswered: false,
    price_usd_micros: '120000',
    at_most_usd_micros: '120000',
    paid_usd_micros: '0',
    may_have_paid_more: false,
    is_dearer: false,
    needs_passphrase: 'no',
    ...overrides,
  };
}

export function publicationDto(
  id: string,
  overrides: Partial<PublicationDto_Serialize> = {},
): PublicationDto_Serialize {
  return {
    id,
    created_at: '1760000000',
    draft_id: null,
    identity_id: 'id-1',
    gateway: 'Gateway',
    account: 'account-1',
    is_on_another_account: false,
    state: 'stopped',
    wish: 'publish',
    reason: null,
    overview: overviewDto(),
    ...overrides,
  };
}

export function progressOf(
  id: string,
  overrides: Partial<PublishProgressChanged> = {},
): PublishProgressChanged {
  return {
    id,
    stage: 'storing',
    record: 0,
    records: 1,
    file: 0,
    files: 1,
    done_bytes: '0',
    total_bytes: '0',
    waiting: false,
    ...overrides,
  };
}
