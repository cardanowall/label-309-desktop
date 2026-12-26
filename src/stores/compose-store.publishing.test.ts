// The price of what is composed, and its way from the form to a publication.

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { ComposeParamsDto_Deserialize, OfferDto_Serialize } from '../bindings';
import { attach } from '../test-support/composing';
import { answer, callsOf, deferred, playCore, say } from '../test-support/core';
import { offerDto, publicationDto, publishedDto } from '../test-support/publishing';
import { secondsLeft, useComposeStore } from './compose-store';
import { usePublicationsStore } from './publications-store';

const IDENTITY = 'id-1';
const CLASSICAL = 'age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqclassical';
const PQC = 'age1pqc1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpqc';

const refuse = (code: string) => () => Promise.reject({ code, message: code });
const form = () => useComposeStore.getState();

async function composeFile(): Promise<void> {
  form().setSealMode('public');
  await attach('content.bin');
}

async function composeForBothSchemes(): Promise<void> {
  await attach('content.bin');
  form().setSealMode('people');
  form().addRecipient(PQC);
  form().addRecipient(CLASSICAL);
}

// The records of each question for a price.
function asked(): ComposeParamsDto_Deserialize[][] {
  return callsOf('quote_request').map(
    (args) => (args as { records: ComposeParamsDto_Deserialize[] }).records,
  );
}

type Submitted = { id: string; offerId: string; draftId: string | null; passphrase: string | null };
const submitted = () => callsOf('publish_submit') as Submitted[];

// Ask for the price of what is composed, and publish at the one that is shown then.
async function publish(passphrase: string | null = null): Promise<void> {
  await form().requestQuote(IDENTITY, 'account-1', 'now');
  await form().publish(form().offer!.id, passphrase);
}

beforeEach(() => {
  useComposeStore.setState({ publishInFlight: false, draftSaveInFlight: false });
  form().reset();
  usePublicationsStore.setState({ unfinished: [], refused: {}, ended: {} });
  let offers = 0;
  playCore({
    hash_file: () => ({ sha256_hex: 'a'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' }),
    quote_request: ({ records }: { records: unknown[] }) =>
      offerDto(
        `offer-${(offers += 1)}`,
        records.map(() => '120000'),
      ),
    publish_submit: () => [publishedDto('poe-1')],
    publications_list: () => [],
    publication_outcome: () => [],
    draft_list: () => [],
  });
});

describe('the price', () => {
  it('is that of everything composed, asked for at once', async () => {
    await composeForBothSchemes();
    await form().requestQuote(IDENTITY, 'account-1', 'now');

    expect(asked()).toHaveLength(1);
    expect(asked()[0]!.map(({ recipients }) => recipients)).toEqual([[PQC], [CLASSICAL]]);
    expect(form().quoteStatus).toBe('ready');
    expect(form().offer?.price_usd_micros).toBe('240000');
  });

  it('is not asked for when there is nothing to publish', async () => {
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    expect(asked()).toHaveLength(0);
    expect(form().quoteStatus).toBe('idle');
  });

  it('can be asked for again, and nothing that is composed changes', async () => {
    await composeForBothSchemes();
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    const { files, recipients, sealMode, sealToSelf, sign, offer } = form();
    await form().requestQuote(IDENTITY, 'account-1', 'now');

    expect(form().offer?.id).not.toBe(offer?.id);
    expect(form()).toMatchObject({ files, recipients, sealMode, sealToSelf, sign });
  });

  it.each([
    ['quote-unavailable', 'unavailable'],
    ['provider-unreachable', 'unavailable'],
    ['rate-limited', 'unavailable'],
    ['record-too-large', 'error'],
    ['quote-rejected', 'error'],
  ])('is not made up when the gateway gives none: %s', async (code, status) => {
    answer({ quote_request: refuse(code) });
    await composeFile();
    await form().requestQuote(IDENTITY, 'account-1', 'now');

    expect(form()).toMatchObject({ offer: null, quoteStatus: status, quoteError: code });
    expect(form().files).toHaveLength(1);

    form().setSign(true);
    expect(form()).toMatchObject({ quoteStatus: 'idle', quoteError: null });
  });

  it('is the one that was asked for last, whichever answer comes first', async () => {
    const answers = [deferred<OfferDto_Serialize>(), deferred<OfferDto_Serialize>()];
    let questions = 0;
    answer({ quote_request: () => answers[questions++]!.promise });
    await composeFile();
    const both = [
      form().requestQuote(IDENTITY, 'account-1', 'now'),
      form().requestQuote(IDENTITY, 'account-1', 'now'),
    ];

    answers[1]!.resolve(offerDto('fresh'));
    await both[1];
    answers[0]!.resolve(offerDto('stale'));
    await both[0];
    expect(form().offer?.id).toBe('fresh');
  });

  it('is void when what is priced changes, also while it is on its way', async () => {
    await composeFile();
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    const before = form().priced;
    form().setSign(true);
    expect(form()).toMatchObject({ offer: null, quoteStatus: 'idle' });
    expect(form().priced).toBeGreaterThan(before);

    const late = deferred<OfferDto_Serialize>();
    answer({ quote_request: () => late.promise });
    const asking = form().requestQuote(IDENTITY, 'account-1', 'now');
    form().invalidateQuote();
    late.resolve(offerDto('late'));
    await asking;
    expect(form()).toMatchObject({ offer: null, quoteStatus: 'idle' });
  });

  it('is good for a while from when it came, whatever the clock said then', () => {
    vi.useFakeTimers({ now: new Date('1999-12-31') });
    const offer = { ...offerDto('offer'), lasts_secs: 60 };
    const priced = { offer, offeredAt: Date.now() };
    expect(secondsLeft(priced)).toBe(60);
    vi.setSystemTime(priced.offeredAt + 45_000);
    expect(secondsLeft(priced)).toBe(15);
    vi.setSystemTime(priced.offeredAt + 61_000);
    expect(secondsLeft(priced)).toBe(0);
    // The clock was set back, and nobody can tell any more.
    vi.setSystemTime(priced.offeredAt - 3_600_000);
    expect(secondsLeft(priced)).toBe(0);
    vi.useRealTimers();
  });
});

describe('a publish', () => {
  it('publishes exactly the offer that was confirmed, in one go', async () => {
    answer({
      publish_submit: () => [publishedDto('poe-pqc'), publishedDto('poe-classical')],
    });
    await composeForBothSchemes();
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    const offerId = form().offer!.id;
    useComposeStore.setState({ draftId: 'draft-1' });

    await form().publish(offerId, null);
    expect(submitted()).toEqual([
      {
        id: expect.stringMatching(/^[0-9a-f-]{36}$/),
        offerId,
        draftId: 'draft-1',
        passphrase: null,
      },
    ]);
    // Each record is known by the scheme it was sealed under.
    expect(form().published.map(({ record, kem }) => [record.poe_id, kem])).toEqual([
      ['poe-pqc', 'mlkem768x25519'],
      ['poe-classical', 'x25519'],
    ]);
    expect(form()).toMatchObject({ publishInFlight: false, publishError: null, draftId: null });
  });

  it('takes no price but the one the user was shown', async () => {
    await composeFile();
    await form().publish('offer-1', null);
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    const shown = form().offer!.id;
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    await form().publish(shown, null);
    expect(submitted()).toHaveLength(0);
    expect(form()).toMatchObject({ publishInFlight: false, publicationId: null });
  });

  it('gives the passphrase to the core and keeps it nowhere', async () => {
    const passphrase = 'correct horse battery staple 309';
    await attach('secret.bin');
    form().setSealMode('passphrase');
    await form().saveDraft();
    await publish(passphrase);

    expect(submitted()[0]?.passphrase).toBe(passphrase);
    const elsewhere = [form(), callsOf('draft_save'), callsOf('quote_request')];
    expect(JSON.stringify(elsewhere)).not.toContain(passphrase);

    // One that was typed in another mode is nobody's business.
    form().reset();
    await composeFile();
    await publish(passphrase);
    expect(submitted()[1]?.passphrase).toBeNull();
  });

  it('puts the form out of reach until it is over, whatever happens to the vault', async () => {
    const end = deferred<unknown>();
    answer({ publish_submit: () => end.promise });
    await composeFile();
    const stop = form().follow();
    const publishing = publish();
    await vi.waitFor(() => expect(form().publishInFlight).toBe(true));

    const { files } = form();
    say('lock-state-changed', { unlocked: false });
    form().reset();
    void form().loadDraft('another');
    await form().requestQuote(IDENTITY, 'account-1', 'now');
    await form().publish(form().offer!.id, null);
    expect(form()).toMatchObject({ publishInFlight: true, files });
    expect(callsOf('draft_load')).toHaveLength(0);

    end.resolve([publishedDto('poe-1')]);
    await publishing;
    expect(submitted()).toHaveLength(1);
    expect(form().publishInFlight).toBe(false);
    stop();
  });

  it('waits for a draft that is being saved, or there would be one of what is published', async () => {
    await composeFile();
    useComposeStore.setState({ draftSaveInFlight: true });
    await publish();
    expect(submitted()).toHaveLength(0);
  });

  it('leaves the form as it was when nothing came of it, with the reason', async () => {
    answer({ publish_submit: refuse('insufficient-funds') });
    await composeFile();
    await publish();

    expect(form()).toMatchObject({
      publishInFlight: false,
      publicationId: null,
      publishError: 'insufficient-funds',
      // The offer was taken up. The next one is asked for by the view.
      offer: null,
      quoteStatus: 'idle',
    });
    expect(form().files.map(({ name }) => name)).toEqual(['content.bin']);
  });

  it('is composed on with the files as they are when one had changed', async () => {
    answer({ publish_submit: refuse('file-changed') });
    await composeFile();
    answer({
      hash_file: () => ({ sha256_hex: 'e'.repeat(64), blake2b256_hex: 'f'.repeat(64), size: '2' }),
    });
    await publish();
    expect(form()).toMatchObject({ publicationId: null, publishError: 'file-changed' });
    await vi.waitFor(() =>
      expect(form().files).toMatchObject([
        { name: 'content.bin', status: 'done', size: '2', sha256Hex: 'e'.repeat(64) },
      ]),
    );
  });

  it('is composed on when it was cancelled before anything was paid', async () => {
    answer({ publish_submit: refuse('cancelled') });
    await composeFile();
    await publish();
    expect(form()).toMatchObject({ publicationId: null, publishError: 'cancelled' });
    expect(form().files).toHaveLength(1);
  });

  it('is done when the gateway has answered by the time the error is looked into', async () => {
    answer({
      publish_submit: refuse('publish-unconfirmed'),
      publication_outcome: () => [publishedDto('poe-1')],
    });
    await composeFile();
    await publish();
    const { id } = submitted()[0]!;
    expect(form()).toMatchObject({ publicationId: id, publishError: null });
    expect(usePublicationsStore.getState().ended[id]).toEqual([publishedDto('poe-1')]);
  });

  it('is not composed anew while nobody can tell what became of it', async () => {
    answer({
      publish_submit: refuse('internal'),
      publication_outcome: refuse('internal'),
    });
    await composeFile();
    await publish();
    expect(form()).toMatchObject({ publishInFlight: false, publicationId: submitted()[0]!.id });
  });

  it('ends also when the core breaks down', async () => {
    answer({ publish_submit: () => Promise.reject(new Error('the bridge is down')) });
    await composeFile();
    await publish();
    expect(form()).toMatchObject({ publishInFlight: false, publishError: 'internal' });
  });

  it.each(['provider-unreachable', 'cancelled', 'publish-unconfirmed'] as const)(
    'becomes a publication that waits when something was paid or sent: %s',
    async (code) => {
      answer({
        publish_submit: refuse(code),
        publications_list: () =>
          submitted().map(({ id }) =>
            publicationDto(id, {
              reason: code,
              state: code === 'publish-unconfirmed' ? 'asking' : 'stopped',
            }),
          ),
      });
      await composeFile();
      await publish();
      expect(form().publicationId).toBe(submitted()[0]!.id);
      expect(form().publishError).toBeNull();
    },
  );
});
