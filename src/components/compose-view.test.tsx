// @vitest-environment jsdom

// The composer as a whole: what stands in the way of a publish and says so, when the
// price is asked for, and what takes the place of the form when a publish does not end
// well. Whole publishes from the first click to the last are in the journeys.

import { act, cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));

import type { HowPublished } from '../bindings';
import { DEFAULT_ROUTE } from '../routes';
import { useActiveIdentityStore } from '../stores/active-identity-store';
import { useComposeStore } from '../stores/compose-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import {
  IDENTITY,
  PROVIDER,
  publish,
  publishable,
  renderComposer,
  resetComposer,
} from '../test-support/composer';
import { answer, callsOf, deferred } from '../test-support/core';
import { chosen, offerDto, publicationDto, publishedDto } from '../test-support/publishing';

const form = () => useComposeStore.getState();
const refuse = (code: string) => () => Promise.reject({ code, message: `core says ${code}` });
const button = (testId: string) => screen.getByTestId<HTMLButtonElement>(testId);
const blockedBy = () => screen.queryByTestId('compose-block-reason')?.getAttribute('data-code');

// A file whose hash is all that is published: nothing has to be confirmed for it.
function composeHash(): void {
  form().addFiles([chosen('a.bin')]);
  form().setSealMode('hashes-only');
}

beforeEach(() => {
  resetComposer();
  useRouteStore.setState({ route: DEFAULT_ROUTE });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe('the form', () => {
  it('sends a user without an identity to make one', async () => {
    answer({ list_identities: () => [] });
    renderComposer();
    fireEvent.click(await screen.findByTestId('compose-no-identities-cta'));
    expect(screen.queryByTestId('compose-publish')).toBeNull();
    expect(useRouteStore.getState().route).toBe('identities');
  });

  it('can be filled in and saved while the vault is locked, only not published', async () => {
    useLockStore.setState({ unlocked: false });
    renderComposer();
    composeHash();
    await waitFor(() => expect(blockedBy()).toBe('needs-unlock'));
    expect(button('compose-publish').disabled).toBe(true);
    fireEvent.click(button('compose-save-draft'));
    await waitFor(() => expect(callsOf('draft_save')).toHaveLength(1));
    expect((await screen.findByTestId('toast')).getAttribute('data-tone')).toBe('done');
  });

  it('publishes as the identity that is active everywhere', async () => {
    const other = { ...IDENTITY, identity_id: 'id-2' };
    answer({ list_identities: () => [IDENTITY, other] });
    useActiveIdentityStore.getState().setActiveIdentity('id-2');
    composeHash();
    renderComposer();
    await publishable();
    act(() => useActiveIdentityStore.getState().setActiveIdentity(IDENTITY.identity_id));
    await publishable();
    const askedFor = callsOf('quote_request') as Array<{ identityId: string }>;
    expect(askedFor.map(({ identityId }) => identityId)).toEqual(['id-2', IDENTITY.identity_id]);
  });

  it('publishes as nobody when whom a draft was for is gone, until the user has chosen', async () => {
    renderComposer();
    composeHash();
    act(() => useComposeStore.setState({ goneAuthor: 'ab'.repeat(32) }));
    await waitFor(() => expect(blockedBy()).toBe('needs-identity'));
    act(() => form().chooseAuthor(IDENTITY.identity_id));
    await publishable();
  });

  it('is cleared on request, when there is something to clear, and had back', async () => {
    renderComposer();
    await screen.findByTestId('compose-publish');
    expect(button('compose-reset').disabled).toBe(true);
    act(composeHash);
    fireEvent.click(button('compose-reset'));
    expect(form().files).toEqual([]);
    expect(button('compose-reset').disabled).toBe(true);
    fireEvent.click((await screen.findByTestId('toast')).querySelector('button')!);
    await waitFor(() => expect(form().files.map(({ name }) => name)).toEqual(['a.bin']));
    expect(form().sealMode).toBe('hashes-only');
  });

  it('stays as it is while the identities are read anew after a lock', async () => {
    renderComposer();
    await screen.findByTestId('compose-publish');
    answer({ list_identities: () => new Promise(() => {}) });
    act(() => useLockStore.setState(({ locks }) => ({ unlocked: false, locks: locks + 1 })));
    expect(screen.queryByTestId('compose-form-fieldset')).not.toBeNull();
    expect(screen.queryByTestId('compose-no-identities')).toBeNull();
  });

  it('says what it means to replace a record without a signature', async () => {
    useComposeStore.setState({ supersedesTx: 'ab'.repeat(32), sign: false });
    renderComposer();
    // The options that are in use are not folded away.
    await screen.findByTestId('compose-supersede-unsigned-hint');
    act(() => form().setSign(true));
    expect(screen.queryByTestId('compose-supersede-unsigned-hint')).toBeNull();
    act(() => {
      form().setSign(false);
      form().setSupersedesTx('');
    });
    expect(screen.queryByTestId('compose-supersede-unsigned-hint')).toBeNull();
  });

  it('publishes a file for everyone only when the user has confirmed that, each time', async () => {
    form().addFiles([chosen('a.bin')]);
    form().setSealMode('public');
    renderComposer();
    await waitFor(() => expect(blockedBy()).toBe('needs-public-ack'));
    fireEvent.click(screen.getByTestId('compose-public-ack'));
    await publishable();

    act(() => {
      form().setSealMode('hashes-only');
      form().setSealMode('public');
    });
    expect(blockedBy()).toBe('needs-public-ack');
    expect(button('compose-publish').disabled).toBe(true);
  });

  it('keeps a passphrase only as long as it is what the record is sealed with', async () => {
    form().addFiles([chosen('a.bin')]);
    form().setSealMode('passphrase');
    renderComposer();
    const typed = () =>
      ['compose-passphrase', 'compose-passphrase-confirm'].map(
        (testId) => screen.getByTestId<HTMLInputElement>(testId).value,
      );
    const type = (testId: string, value: string) =>
      fireEvent.change(screen.getByTestId(testId), { target: { value } });
    await screen.findByTestId('compose-passphrase');

    type('compose-passphrase', 'one-passphrase');
    type('compose-passphrase-confirm', 'another');
    expect(screen.queryByTestId('compose-passphrase-mismatch')).not.toBeNull();
    expect(button('compose-publish').disabled).toBe(true);
    type('compose-passphrase-confirm', 'one-passphrase');
    await publishable();

    act(() => form().setSealMode('hashes-only'));
    expect(screen.queryByTestId('compose-passphrase')).toBeNull();
    act(() => form().setSealMode('passphrase'));
    expect(typed()).toEqual(['', '']);

    // Nor does it stay for another form, which is to be sealed with one as well.
    type('compose-passphrase', 'one-passphrase');
    type('compose-passphrase-confirm', 'one-passphrase');
    act(() => form().reset());
    fireEvent.click((await screen.findByTestId('toast')).querySelector('button')!);
    await waitFor(() => expect(form().sealMode).toBe('passphrase'));
    expect(typed()).toEqual(['', '']);
  });

  it('waits with a publish for a draft that is being saved', async () => {
    const end = deferred<null>();
    answer({ draft_save: () => end.promise });
    renderComposer();
    composeHash();
    await publishable();
    fireEvent.click(button('compose-save-draft'));
    await waitFor(() => expect(button('compose-publish').disabled).toBe(true));
    expect(button('compose-save-draft').disabled).toBe(true);
    end.resolve(null);
    await publishable();
  });

  it('cannot be changed while it is published, but the publish can be cancelled', async () => {
    const end = deferred<unknown>();
    let running = () =>
      (callsOf('publish_submit') as Array<{ id: string }>).map(({ id }) =>
        publicationDto(id, { state: 'running' }),
      );
    answer({
      publish_submit: () => end.promise,
      publication_cancel: () => true,
      publications_list: () => running(),
    });
    renderComposer();
    composeHash();
    await publish();
    await waitFor(() =>
      expect(screen.getByTestId<HTMLFieldSetElement>('compose-form-fieldset').disabled).toBe(true),
    );
    await act(() => usePublicationsStore.getState().refresh());
    fireEvent.click(await screen.findByTestId('publication-cancel'));
    const [{ id }] = callsOf('publish_submit') as [{ id: string }];
    await waitFor(() => expect(callsOf('publication_cancel')).toEqual([{ id }]));
    running = () => [];
    end.reject({ code: 'cancelled', message: '' });
    await waitFor(() =>
      expect(screen.getByTestId<HTMLFieldSetElement>('compose-form-fieldset').disabled).toBe(false),
    );
    // That is what the user wanted, and no error.
    expect(screen.queryByTestId('compose-publish-error')).toBeNull();
    expect(screen.queryByTestId('compose-cancelled')).not.toBeNull();
  });
});

describe('the price', () => {
  const askedTimes = () => callsOf('quote_request').length;

  it('is asked for by itself, and again when what is composed changes', async () => {
    // A Merkle batch alone is something to publish, also in a mode that would seal files.
    form().setMerkleEnabled(true);
    form().setMerkleLeavesText('aa'.repeat(32));
    renderComposer();
    await waitFor(() => expect(form().quoteStatus).toBe('ready'), { timeout: 3000 });
    expect(askedTimes()).toBe(1);

    fireEvent.click(screen.getByTestId('compose-merkle-manifest'));
    expect(form().offer).toBeNull();
    await waitFor(() => expect(askedTimes()).toBe(2), { timeout: 3000 });
  });

  it.each([
    [
      'another gateway',
      [() => useProviderStore.setState({ active: { ...PROVIDER, account: 'another' } })],
    ],
    [
      'another opening of the vault',
      [
        () => useLockStore.setState({ unlocked: false }),
        () => useLockStore.setState({ unlocked: true }),
      ],
    ],
  ])('is that of %s after a change', async (_, changes) => {
    composeHash();
    renderComposer();
    await publishable();
    for (const change of changes) act(change);
    expect(form().offer).toBeNull();
    await publishable();
    expect(askedTimes()).toBeGreaterThan(1);
  });

  it.each([
    [
      'identity',
      () =>
        useActiveIdentityStore.getState().setActiveIdentity('22222222-2222-4222-8222-222222222222'),
    ],
    ['gateway', () => useProviderStore.setState({ active: { ...PROVIDER, account: 'another' } })],
    ['lock', () => useLockStore.setState(({ locks }) => ({ locks: locks + 1 }))],
  ])('is not that of what was so before: another %s while the user was away', async (_, change) => {
    answer({
      list_identities: () => [
        IDENTITY,
        { ...IDENTITY, identity_id: '22222222-2222-4222-8222-222222222222' },
      ],
    });
    composeHash();
    const { unmount } = renderComposer();
    await publishable();
    const before = form().offer!.id;
    unmount();
    act(change);
    renderComposer();
    await waitFor(() => expect(form().offer?.id).not.toBe(before));
    await publishable();
    expect(form().offer?.id).not.toBe(before);
  });

  it('is asked for anew with the files as they are when one was read again as a leaf', async () => {
    let digest = 'a';
    answer({
      hash_file: () => ({
        sha256_hex: digest.repeat(64),
        blake2b256_hex: 'b'.repeat(64),
        size: '1',
      }),
      quote_request: ({ records }: { records: Array<{ files: Array<{ sha256_hex: string }> }> }) =>
        records[0]!.files[0]!.sha256_hex === digest.repeat(64)
          ? offerDto('good')
          : refuse('file-changed')(),
    });
    composeHash();
    renderComposer();
    await publishable();
    digest = 'e';
    form().setMerkleEnabled(true);
    form().addMerkleFiles([chosen('a.bin')]);
    await waitFor(() => expect(form().files[0]?.sha256Hex).toBe('e'.repeat(64)), { timeout: 3000 });
    await publishable();
    expect(form().offer?.id).toBe('good');
  });

  it('is renewed when it is no longer good, and when the gateway had none', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const answers = [
      refuse('quote-unavailable'),
      () => ({ ...offerDto('short'), lasts_secs: 1 }),
      () => offerDto('good'),
    ];
    answer({ quote_request: () => answers[askedTimes() - 1]!() });
    composeHash();
    renderComposer();
    await waitFor(() => expect(form().quoteStatus).toBe('unavailable'));
    await act(() => vi.advanceTimersByTimeAsync(5100));
    await waitFor(() => expect(form().offer?.id).toBe('short'));
    await act(() => vi.advanceTimersByTimeAsync(3000));
    await waitFor(() => expect(form().offer?.id).toBe('good'));
  });

  it('is asked for once when it is refused for good', async () => {
    answer({ quote_request: refuse('mixed-kem') });
    composeHash();
    renderComposer();
    await waitFor(() => expect(blockedBy()).toBe('no-price'), { timeout: 3000 });
    await act(() => new Promise((resolve) => setTimeout(resolve, 600)));
    expect(askedTimes()).toBe(1);
  });

  it('is asked for again only after the user was, when the keychain withheld the key', async () => {
    const asked = deferred<null>();
    answer({
      quote_request: refuse('keychain-unavailable'),
      ask_keychain_again: () => asked.promise,
    });
    composeHash();
    renderComposer();
    await waitFor(() => expect(blockedBy()).toBe('no-price'), { timeout: 3000 });
    const before = askedTimes();
    answer({ quote_request: () => offerDto('good') });
    fireEvent.click(screen.getByTestId('compose-block-again'));
    expect(callsOf('ask_keychain_again')).toHaveLength(1);
    expect(askedTimes()).toBe(before);
    asked.resolve(null);
    await waitFor(() => expect(form().offer?.id).toBe('good'));
  });
});

const PASSPHRASES = ['compose-passphrase', 'compose-passphrase-confirm'];
const passphrasesTyped = () =>
  PASSPHRASES.map((testId) => screen.getByTestId<HTMLInputElement>(testId).value);

// Seal a file with a passphrase that is typed twice.
async function typePassphrase(): Promise<void> {
  form().addFiles([chosen('a.bin')]);
  form().setSealMode('passphrase');
  renderComposer();
  await screen.findByTestId('compose-passphrase');
  for (const testId of PASSPHRASES) {
    fireEvent.change(screen.getByTestId(testId), { target: { value: 'one-passphrase' } });
  }
}

describe('the passphrase', () => {
  it.each([
    // A lock puts secrets away, also when the vault was locked already.
    ['the vault is locked', [() => useLockStore.setState(({ locks }) => ({ locks: locks + 1 }))]],
    [
      'another mode is chosen',
      [() => form().setSealMode('people'), () => form().setSealMode('passphrase')],
    ],
  ])('is gone when %s', async (_, changes) => {
    await typePassphrase();
    expect(passphrasesTyped()).toEqual(['one-passphrase', 'one-passphrase']);
    for (const change of changes) act(change);
    // The identities are read anew after a lock.
    await screen.findByTestId('compose-passphrase');
    expect(passphrasesTyped()).toEqual(['', '']);
  });
});

describe('the balance', () => {
  it('has to cover the whole price, and is asked for again on request', async () => {
    // At first it covers the first record, but not both.
    const balances = ['1300000', '1500000'];
    answer({
      quote_request: () => offerDto('offer-1', ['1200000', '300000']),
      get_balance: () => ({ account: 'account-1', balance_usd_micros: balances.shift() }),
    });
    composeHash();
    renderComposer();
    await waitFor(() => expect(blockedBy()).toBe('needs-funds'), { timeout: 3000 });
    const isShort = () => screen.getByTestId('compose-balance').dataset['insufficient'];
    expect(isShort()).toBe('true');
    fireEvent.click(screen.getByTestId('compose-block-again'));
    await publishable();
    expect(isShort()).toBe('false');
  });
});

describe('the question before a publish', () => {
  const ask = async () => {
    composeHash();
    renderComposer();
    await publishable();
    fireEvent.click(button('compose-publish'));
    await screen.findByTestId('compose-confirm-dialog');
  };
  const isAsked = () => screen.queryByTestId('compose-confirm-dialog') !== null;

  it.each([
    ['the price is no longer good', () => form().invalidateQuote()],
    ['there is another price', () => useComposeStore.setState({ offer: offerDto('another') })],
    ['the vault is locked', () => useLockStore.setState({ unlocked: false })],
  ])('goes away with what it asked about: %s', async (_, change) => {
    await ask();
    act(change);
    await waitFor(() => expect(isAsked()).toBe(false));
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(callsOf('publish_submit')).toHaveLength(0);
  });

  it('names what is published', async () => {
    form().setMerkleEnabled(true);
    form().setMerkleLeavesText(['aa', 'bb'].map((byte) => byte.repeat(32)).join('\n'));
    await ask();
    const { files, mode, leaves } = screen.getByTestId('compose-confirm-contents').dataset;
    expect([files, mode, leaves]).toEqual(['1', 'hashes-only', '2']);
    // Whether everybody sees the list, or only its root.
    const list = () => document.querySelector<HTMLElement>('[data-list]')?.dataset['list'];
    expect(list()).toBe('public');
    cleanup();
    act(() => form().setMerkleUploadManifest(false));
    await ask();
    expect(list()).toBe('kept');
  });

  it('says whether the same was published before, or may have been', async () => {
    const warning = async (): Promise<string | null> => {
      cleanup();
      act(() => form().invalidateQuote());
      await ask();
      return screen.queryByTestId('compose-confirm-published-before')?.textContent ?? null;
    };
    const publishedBefore = (how: HowPublished): void =>
      answer({
        quote_request: () => ({
          ...offerDto('again'),
          published_before: { created_at: '1760000000', how },
        }),
      });
    expect(await warning()).toBeNull();
    const warnings = new Set<string | null>();
    for (const how of ['published', 'given-up', 'failed'] as const) {
      publishedBefore(how);
      const said = await warning();
      expect(said, how).toContain('2025');
      warnings.add(said);
    }
    expect(warnings.size).toBe(3);
  });

  it('names the gateway, and warns when it is on a test network', async () => {
    const where = (testId: string) => screen.queryByTestId(testId)?.textContent;
    await ask();
    expect(where('compose-confirm-where')).toContain('My gateway');
    expect(where('compose-confirm-test-network')).toBeUndefined();
    cleanup();
    act(() => form().invalidateQuote());
    answer({ quote_request: () => ({ ...offerDto('trial'), network: 'preview' }) });
    await ask();
    expect(where('compose-confirm-where')).toBeUndefined();
    expect(where('compose-confirm-test-network')).toMatch(/My gateway.*preview/);
  });

  it('names who signs it, and whose copy of the files is in it', async () => {
    const said = () => {
      const { textContent, dataset } = screen.getByTestId('compose-confirm-author');
      return [dataset['signed'], dataset['copy'], textContent?.includes('Ada at work')];
    };
    answer({
      list_identities_labeled: () => [{ identity_id: IDENTITY.identity_id, label: 'Ada at work' }],
    });
    await ask();
    await waitFor(() => expect(said()).toEqual(['true', 'false', true]));
    cleanup();
    act(() => form().setSign(false));
    await ask();
    expect(said()).toEqual(['false', 'false', false]);
    cleanup();
    act(() => form().setSealMode('people'));
    renderComposer();
    await publishable();
    fireEvent.click(button('compose-publish'));
    await waitFor(() => expect(said()).toEqual(['false', 'true', true]));
  });

  it('says again that the address of a recipient is another one', async () => {
    form().addFiles([chosen('a.bin')]);
    form().setSealMode('people');
    form().addRecipient(`age1${'q'.repeat(58)}`);
    const ada = { ed25519Pub: 'a1'.repeat(32), label: 'Ada', isGone: false };
    useComposeStore.setState({ readdressed: [ada] });
    renderComposer();
    await publishable();
    fireEvent.click(button('compose-publish'));
    const question = within(await screen.findByTestId('compose-confirm-dialog'));
    expect(question.getByTestId('compose-readdressed').textContent).toContain('Ada');
  });

  it('takes the passphrase away with the answer', async () => {
    const end = deferred<unknown>();
    answer({ publish_submit: () => end.promise });
    await typePassphrase();
    await publish();
    await waitFor(() => expect(callsOf('publish_submit')).toHaveLength(1));
    expect(callsOf('publish_submit')[0]).toMatchObject({ passphrase: 'one-passphrase' });
    expect(passphrasesTyped()).toEqual(['', '']);
    end.resolve([publishedDto('poe-1')]);
    await screen.findByTestId('compose-success');
  });
});

describe('a publish that fails', () => {
  it('gives the form back with the reason and a new price', async () => {
    answer({ publish_submit: refuse('insufficient-funds') });
    composeHash();
    renderComposer();
    await publish();
    const error = await screen.findByTestId('compose-publish-error');
    expect(error.getAttribute('data-error-code')).toBe('insufficient-funds');
    expect(error.textContent).not.toContain('core says');
    expect(form().files).toHaveLength(1);
    await publishable();
    expect(callsOf('quote_request')).toHaveLength(2);
  });

  it.each([
    ['already-under-way', 'compose-problem-sent', 'sent'],
    ['key-rejected', 'compose-problem-settings', 'settings'],
  ] as const)('leads to where it is put right: %s', async (code, testId, route) => {
    renderComposer();
    await screen.findByTestId('compose-publish');
    act(() => useComposeStore.setState({ publishError: code }));
    fireEvent.click(screen.getByTestId(testId));
    expect(useRouteStore.getState().route).toBe(route);
  });

  // The core keeps the publication, for something was paid for it.
  async function failWithALoss(): Promise<string> {
    answer({
      publish_submit: refuse('upload-failed'),
      publications_list: () =>
        (callsOf('publish_submit') as Array<{ id: string }>).map(({ id }) =>
          publicationDto(id, { reason: 'upload-failed' }),
        ),
    });
    composeHash();
    renderComposer();
    await publish();
    await screen.findByTestId('unfinished-publication');
    return form().publicationId!;
  }

  it('waits in the place of the form when something was paid for it', async () => {
    const id = await failWithALoss();
    expect(screen.queryByTestId('compose-publish')).toBeNull();

    // Also when the user comes back later.
    cleanup();
    renderComposer();
    await screen.findByTestId('unfinished-publication');

    answer({ publication_continue: () => [publishedDto('poe-1')], publications_list: () => [] });
    fireEvent.click(screen.getByTestId('publication-continue'));
    await screen.findByTestId('compose-success');
    expect(callsOf('publication_continue')).toEqual([
      {
        id,
        agreed: { price_usd_micros: '120000', account: 'account-1', reason: 'upload-failed' },
        passphrase: null,
      },
    ]);
  });

  it('gives the form back when the user gives it up', async () => {
    await failWithALoss();
    answer({ publication_give_up: () => true, publications_list: () => [] });
    fireEvent.click(screen.getByTestId('publication-give-up'));
    fireEvent.click(await screen.findByTestId('publication-give-up-confirm'));
    await publishable();
    expect(form().files.map(({ name }) => name)).toEqual(['a.bin']);
  });

  it('is not taken for published before the core says so', async () => {
    const id = await failWithALoss();
    // The app has asked the gateway by itself, and the publication is over.
    const records = deferred<unknown>();
    answer({ publications_list: () => [], publication_outcome: () => records.promise });
    act(() => usePublicationsStore.setState({ unfinished: [] }));
    expect(screen.queryByTestId('compose-success')).toBeNull();
    expect(screen.queryByTestId('compose-publish')).toBeNull();
    await waitFor(() => expect(callsOf('publication_outcome')).toContainEqual({ id }));
    records.resolve([]);
    await screen.findByTestId('compose-publish');
  });

  it('is found published when the app was not told of it', async () => {
    await failWithALoss();
    answer({ publications_list: () => [], publication_outcome: () => [publishedDto('poe-1')] });
    act(() => usePublicationsStore.setState({ unfinished: [] }));
    await screen.findByTestId('compose-success');
  });

  it('says so when nobody can tell what became of it', async () => {
    await failWithALoss();
    answer({ publications_list: () => [], publication_outcome: refuse('internal') });
    act(() => usePublicationsStore.setState({ unfinished: [] }));
    await screen.findByTestId('compose-ending-error');
    expect(screen.queryByTestId('compose-publish')).toBeNull();
  });
});

describe('what was published', () => {
  it('does not call a record published that the gateway could not get out', async () => {
    const success = () =>
      ['data-published', 'data-submitted'].map((name) =>
        screen.getByTestId('compose-success').getAttribute(name),
      );
    answer({ publish_submit: () => [publishedDto('poe-1'), publishedDto('poe-2')] });
    composeHash();
    renderComposer();
    await publish();
    await screen.findByTestId('compose-success');
    expect(success()).toEqual(['0', '2']);
    const tell = (poe_id: string, status: string) =>
      act(() => {
        const { sentByPoeId } = form();
        const told = { poe_id, status, tx_hash: null };
        useComposeStore.setState({ sentByPoeId: { ...sentByPoeId, [poe_id]: told } });
      });
    expect(screen.queryByTestId('compose-success-failed')).toBeNull();
    tell('poe-2', 'failed');
    // The other is on its way still.
    expect(success()).toEqual(['0', '1']);
    expect(screen.queryByTestId('compose-success-failed')).not.toBeNull();
    tell('poe-1', 'confirmed');
    expect(success()).toEqual(['1', '1']);
    tell('poe-1', 'failed');
    expect(success()).toEqual(['0', '0']);
  });

  it('is not in the form any more, and the form is empty for the next time', async () => {
    composeHash();
    const { unmount } = renderComposer();
    await publish();
    await screen.findByTestId('compose-success');
    expect(screen.queryByTestId('compose-publish')).toBeNull();
    act(() =>
      useComposeStore.setState({
        sentByPoeId: {
          'poe-1': { poe_id: 'poe-1', status: 'confirmed', tx_hash: 'ab'.repeat(32) },
        },
      }),
    );
    expect(screen.getByTestId('compose-success-tx').textContent).toContain('ab');

    unmount();
    renderComposer();
    await screen.findByTestId('compose-publish');
    expect(form()).toMatchObject({ files: [], published: [], publicationId: null });
  });
});
