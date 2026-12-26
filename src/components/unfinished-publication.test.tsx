// @vitest-environment jsdom

// What the user sees of a publication that is not finished, and what they can do with it
// in each of its states. Texts are only told apart from one another here, never quoted.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { IpcErrorCode, PublicationDto_Serialize } from '../bindings';
import { publicationProblem } from '../lib/publication-problems';
import { useLockStore } from '../stores/lock-store';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { answer, callsOf, deferred, playCore } from '../test-support/core';
import { renderWithIntl } from '../test-support/intl';
import { chosen, overviewDto, progressOf, publicationDto } from '../test-support/publishing';
import { UnfinishedPublication } from './unfinished-publication';

function show(overrides: Partial<PublicationDto_Serialize> = {}): void {
  const publication = publicationDto('a', overrides);
  answer({ publications_list: () => [publication] });
  usePublicationsStore.setState({ unfinished: [publication] });
  cleanup();
  renderWithIntl(
    <QueryClientProvider client={new QueryClient()}>
      <UnfinishedPublication publication={publication} />
    </QueryClientProvider>,
  );
}

const text = () => screen.getByTestId('unfinished-publication').querySelector('p')?.textContent;
const shown = (testId: string): boolean => screen.queryByTestId(testId) !== null;
const button = (testId: string) => screen.getByTestId<HTMLButtonElement>(testId);
const type = (testId: string, value: string): void =>
  void fireEvent.change(screen.getByTestId(testId), { target: { value } });

// What is agreed to by continuing one at this price.
const agreed = (price_usd_micros: string) => ({
  price_usd_micros,
  account: 'account-1',
  reason: null,
});

beforeEach(() => {
  playCore({
    list_identities: () => [],
    list_identities_labeled: () => [],
    publication_continue: () => [],
  });
  usePublicationsStore.setState({ progress: {}, goingOn: {}, refused: {}, ended: {} });
  useLockStore.setState({ unlocked: true, identityCount: 1, hydrated: true });
  useRouteStore.setState({ route: 'sent' });
});

afterEach(cleanup);

describe('one that is running', () => {
  it('shows the step it is at, and that the gateway does not answer', () => {
    show({ state: 'running' });
    expect(screen.getByRole('progressbar').hasAttribute('aria-valuenow')).toBe(false);
    act(() =>
      usePublicationsStore.setState({
        progress: { a: progressOf('a', { done_bytes: '5', total_bytes: '20', waiting: true }) },
      }),
    );
    expect(screen.getByTestId('publication-stage').getAttribute('data-stage')).toBe('storing');
    expect(screen.getByRole('progressbar').getAttribute('aria-valuenow')).toBe('25');
    expect(shown('publication-waiting')).toBe(true);
    // It can only be cancelled.
    expect(shown('publication-continue')).toBe(false);
    expect(shown('publication-give-up')).toBe(false);
  });

  it('is cancelled once, and says so when it goes on all the same', async () => {
    const end = deferred<boolean>();
    show({ state: 'running' });
    answer({ publication_cancel: () => end.promise });
    fireEvent.click(button('publication-cancel'));
    expect(button('publication-cancel').disabled).toBe(true);
    end.resolve(false);
    await waitFor(() => expect(shown('publication-goes-on')).toBe(true));
    expect(callsOf('publication_cancel')).toHaveLength(1);
  });

  it('can be cancelled as soon as the core has it', () => {
    const publication = publicationDto('a', { state: 'running' });
    show(publication);
    act(() => usePublicationsStore.setState({ unfinished: [] }));
    expect(button('publication-cancel').disabled).toBe(true);
    act(() => usePublicationsStore.setState({ unfinished: [publication] }));
    expect(button('publication-cancel').disabled).toBe(false);
  });
});

describe('one that waits', () => {
  it('goes on for the price that is shown', async () => {
    show({
      overview: overviewDto({ price_usd_micros: '450000', paid_usd_micros: '200000' }),
    });
    const price = screen.getByTestId('publication-price').textContent;
    expect(price).toContain('$0.4500');
    expect(price).toContain('$0.2000');
    fireEvent.click(button('publication-continue'));
    await waitFor(() =>
      expect(callsOf('publication_continue')).toEqual([
        { id: 'a', agreed: agreed('450000'), passphrase: null },
      ]),
    );
  });

  it('warns of a higher price and of another account before it goes on', () => {
    show();
    expect(shown('publication-dearer') || shown('publication-another-account')).toBe(false);
    show({ is_on_another_account: true, overview: overviewDto({ is_dearer: true }) });
    expect(shown('publication-dearer') && shown('publication-another-account')).toBe(true);
    // A record that may be out there would be paid for twice, which is another matter.
    const text = screen.getByTestId('publication-another-account').textContent;
    show({ is_on_another_account: true, overview: overviewDto({ is_unanswered: true }) });
    expect(screen.getByTestId('publication-another-account').textContent).not.toBe(text);
  });

  it('says that it may be published already as long as it is not continued after a restore', () => {
    const problem = () => screen.queryByTestId('publication-restored')?.textContent;
    show({ wish: 'unknown' });
    const restored = text();
    expect(problem()).toBeUndefined();
    // Something else stands in the way too, and is told as well.
    show({ wish: 'unknown', reason: 'insufficient-funds' });
    expect(text()).not.toBe(restored);
    expect(problem()).toBe(restored);
  });

  it('says what is paid already as exactly as that is known', () => {
    const price = (overview: Parameters<typeof overviewDto>[0]) => {
      show({ overview: overviewDto(overview) });
      return screen.getByTestId('publication-price').textContent;
    };
    const paid = { paid_usd_micros: '20000' };
    const all = [
      price({}),
      price({ may_have_paid_more: true }),
      price(paid),
      price({ ...paid, may_have_paid_more: true }),
    ];
    expect(new Set(all).size).toBe(all.length);
    expect(all.slice(2).every((one) => one?.includes('$0.0200'))).toBe(true);
  });

  it('does not count a record as published that failed', () => {
    const records = (records_failed: number) => {
      show({ overview: overviewDto({ records: 3, records_done: 2, records_failed }) });
      return screen.getByTestId('unfinished-publication').querySelector('dd')?.textContent;
    };
    expect(records(1)).not.toBe(records(0));
  });

  it('says how much it may come to, when that is more than the price', () => {
    show();
    expect(shown('publication-at-most')).toBe(false);
    show({ overview: overviewDto({ at_most_usd_micros: '126000' }) });
    expect(screen.getByTestId('publication-at-most').textContent).toContain('$0.1260');
  });

  it('forgets the passphrase that was being typed when the vault is locked', () => {
    show({ overview: overviewDto({ needs_passphrase: 'same' }) });
    type('publication-passphrase', 'as before');
    // The two may be seen as one change.
    act(() => useLockStore.setState({ locks: useLockStore.getState().locks + 1 }));
    expect(screen.getByTestId<HTMLInputElement>('publication-passphrase').value).toBe('');
  });

  it('goes on after the user has said where its files are', async () => {
    show({ overview: overviewDto({ missing_files: ['plan.pdf'] }) });
    expect(shown('publication-continue')).toBe(false);
    expect(screen.getByTestId('publication-files-missing').textContent).toContain('plan.pdf');

    let placed = 0;
    answer({
      pick_files: () => [chosen('other.pdf'), chosen('renamed.pdf')],
      hash_file: () => ({ size: '7', sha256_hex: 'ab', blake2b256_hex: 'cd' }),
      publication_place_files: () => placed,
    });
    fireEvent.click(button('publication-choose-files'));
    await screen.findByRole('alert');
    expect(callsOf('publication_place_files')).toEqual([
      { id: 'a', files: [chosen('other.pdf').id, chosen('renamed.pdf').id] },
    ]);
    placed = 1;
    fireEvent.click(button('publication-choose-files'));
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    await waitFor(() => expect(button('publication-choose-files').disabled).toBe(false));
  });

  it('takes a file from another place when it cannot be read where it was', async () => {
    show({ reason: 'file-unavailable' });
    expect(shown('publication-continue')).toBe(true);
    // One that cannot be read is not of anything.
    answer({
      pick_files: () => [chosen('plan.pdf')],
      hash_file: () => {
        throw { code: 'file-unavailable', message: '' };
      },
    });
    fireEvent.click(button('publication-choose-files'));
    await waitFor(() => expect(usePublicationsStore.getState().refused['a']).toBeDefined());
    expect(callsOf('publication_place_files')).toEqual([]);
    // Nor is there anything to choose when it waits for something else.
    show({ reason: 'insufficient-funds' });
    expect(shown('publication-choose-files')).toBe(false);
  });

  it('needs an open vault', () => {
    useLockStore.setState({ unlocked: false });
    show();
    expect(shown('publication-continue')).toBe(false);
    expect(shown('publication-unlock')).toBe(true);
    // Giving it up needs no key.
    expect(button('publication-give-up').disabled).toBe(false);
  });

  it('asks for the passphrase the first files were sealed with once, and for a new one twice', async () => {
    show({ overview: overviewDto({ needs_passphrase: 'same' }) });
    expect(button('publication-continue').disabled).toBe(true);
    type('publication-passphrase', 'as before');
    expect(shown('publication-passphrase-again')).toBe(false);
    expect(button('publication-continue').disabled).toBe(false);

    show({ overview: overviewDto({ needs_passphrase: 'new' }) });
    type('publication-passphrase', 'a new one');
    type('publication-passphrase-again', 'another');
    expect(button('publication-continue').disabled).toBe(true);
    type('publication-passphrase-again', 'a new one');
    fireEvent.click(button('publication-continue'));
    expect(screen.getByTestId<HTMLInputElement>('publication-passphrase').value).toBe('');
    await waitFor(() =>
      expect(callsOf('publication_continue')).toEqual([
        { id: 'a', agreed: agreed('120000'), passphrase: 'a new one' },
      ]),
    );
  });

  it('says why it could not go on', async () => {
    show();
    answer({
      publication_continue: () => Promise.reject({ code: 'price-changed', message: 'core' }),
    });
    fireEvent.click(button('publication-continue'));
    const alert = await screen.findByRole('alert');
    expect(alert.getAttribute('data-refused')).toBe('price-changed');
    expect(button('publication-continue').disabled).toBe(false);
  });

  it('leads to the settings when that is where it is put right', () => {
    show({ reason: 'upload-failed' });
    expect(shown('publication-settings')).toBe(false);
    show({ reason: 'key-rejected' });
    fireEvent.click(button('publication-settings'));
    expect(useRouteStore.getState().route).toBe('settings');
  });

  it('tells every reason it can stop for apart', () => {
    const codes: IpcErrorCode[] = [
      ...(['insufficient-funds', 'account-in-arrears', 'key-rejected'] as const),
      ...(['no-active-provider', 'provider-unreachable', 'rate-limited'] as const),
      ...(['quote-unavailable', 'quote-rejected', 'price-changed', 'upload-failed'] as const),
      ...(['storage-rejected', 'storage-unavailable', 'file-unavailable'] as const),
      ...(['file-changed', 'disk-failed', 'publish-rejected', 'sealed-copy-lost'] as const),
      ...(['record-damaged', 'network-changed', 'account-changed'] as const),
      ...(['keychain-unavailable', 'locked', 'internal'] as const),
    ];
    const reasons = new Set(codes.map(publicationProblem));
    expect(reasons.size).toBe(codes.length);
    // When nothing stands in the way, it is what the user wanted of it last.
    const wishes = ['publish', 'cancel', 'unknown'] as const;
    const all = [
      ...codes.map((reason) => ({ reason })),
      ...wishes.map((wish) => ({ reason: null, wish })),
    ];
    const texts = all.map((overrides) => {
      show(overrides);
      return text();
    });
    expect(new Set(texts).size).toBe(all.length);
  });
});

describe('one the gateway is asked about', () => {
  const asking = { state: 'asking', overview: overviewDto({ is_unanswered: true }) } as const;

  it('has nothing to continue', () => {
    show(asking);
    expect(shown('publication-continue')).toBe(false);
    expect(shown('publication-give-up')).toBe(true);
  });

  it('says what the user wanted, and whether the gateway is being asked at all', () => {
    const texts = [true, false].flatMap((unlocked) => {
      useLockStore.setState({ unlocked });
      return (['publish', 'cancel', 'unknown'] as const).map((wish) => {
        show({ ...asking, wish });
        return text();
      });
    });
    expect(new Set(texts).size).toBe(6);
  });
});

describe('giving one up', () => {
  // What the user is told they lose.
  function losses(overview: Parameters<typeof overviewDto>[0] | null): string {
    show({ overview: overview === null ? null : overviewDto(overview) });
    fireEvent.click(button('publication-give-up'));
    return screen.getByTestId('publication-give-up-dialog').textContent ?? '';
  }

  it('says first what is lost, as far as that is known', () => {
    const paid = losses({ paid_usd_micros: '200000' });
    expect(paid).toContain('$0.2000');
    const all = [
      paid,
      losses({}),
      losses({ may_have_paid_more: true }),
      losses({ paid_usd_micros: '200000', may_have_paid_more: true }),
      losses({ is_unanswered: true }),
      losses({ records: 2, records_done: 1 }),
      // It cannot be read, so nothing is known of it.
      losses(null),
    ];
    expect(new Set(all).size).toBe(all.length);
  });

  it('happens only when the user confirms it', async () => {
    answer({ publication_give_up: () => true });
    losses({});
    fireEvent.click(screen.getAllByRole('button').find((one) => one.textContent !== '')!);
    await waitFor(() => expect(shown('publication-give-up-dialog')).toBe(false));
    expect(callsOf('publication_give_up')).toEqual([]);

    fireEvent.click(button('publication-give-up'));
    fireEvent.click(button('publication-give-up-confirm'));
    await waitFor(() => expect(callsOf('publication_give_up')).toEqual([{ id: 'a' }]));
  });

  it('is all that can be done with one that cannot be read', () => {
    show({ overview: null, reason: 'record-damaged' });
    expect(shown('publication-continue')).toBe(false);
    expect(shown('publication-give-up')).toBe(true);
  });
});
