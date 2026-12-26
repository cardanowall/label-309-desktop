// The recipients who are contacts, while the address book changes.

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { ContactDto_Serialize, DraftRecipient_Serialize } from '../bindings';
import { attach } from '../test-support/composing';
import { answer, callsOf, deferred, playCore } from '../test-support/core';
import { offerDto } from '../test-support/publishing';
import { deriveBlockReason, useComposeStore } from './compose-store';
import { useContactsStore } from './contacts-store';
import { usePublicationsStore } from './publications-store';

const ONE = 'age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqone';
const TWO = 'age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqtwo';
const PQC = 'age1pqc1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpqc';

const ADA: ContactDto_Serialize = {
  ed25519_pub: 'a1'.repeat(32),
  label: 'Ada',
  fingerprint: 'AAAA',
  x25519_recipient: ONE,
  xwing_recipient: null,
  verified_via: null,
  verified_at: null,
  notes: null,
  added_at: '1760000000',
};

const form = () => useComposeStore.getState();
const addresses = () => form().recipients.map(({ classical, pqc }) => [classical, pqc]);
const inTheBook = (...contacts: readonly ContactDto_Serialize[]) =>
  useContactsStore.setState({ contacts: [...contacts], phase: 'ready' });
const news = () => form().readdressed.map(({ label, isGone }) => [label, isGone]);

// What is read of a draft that has Ada as its recipient.
const draftFor = (address: Pick<DraftRecipient_Serialize, 'classical' | 'post_quantum'>): void =>
  answer({
    draft_load: () => ({
      fields: {
        files: [],
        merkle: {
          is_on: false,
          text: '',
          hash_each_line: false,
          upload_manifest: true,
          files: [],
        },
        mode: 'people',
        seal_to_self: true,
        recipients: [{ ...address, added: [], label: 'Ada', signing_key: ADA.ed25519_pub }],
        scheme_preference: 'x25519',
        sign: false,
        author: null,
        supersedes_tx: null,
      },
      files: [],
      publication_id: null,
      updated_at: '1760000000',
    }),
  });

const price = async (): Promise<void> => {
  await form().requestQuote('id-1', 'account-1', 'now');
  expect(form().offer).not.toBeNull();
};

beforeEach(async () => {
  useComposeStore.setState({ publishInFlight: false, draftSaveInFlight: false });
  inTheBook(ADA);
  form().reset();
  usePublicationsStore.setState({ unfinished: [], ended: {} });
  playCore({
    hash_file: () => ({ sha256_hex: 'c'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' }),
    draft_list: () => [],
    publications_list: () => [],
    publication_outcome: () => [],
    quote_request: () => offerDto('offer-1'),
  });
  form().setSealMode('people');
  await attach('for-ada.bin');
  form().addContactRecipient(ADA);
});

describe('a contact who has got another address', () => {
  it('is sealed to by that, at a new price, and the user is told', async () => {
    await price();
    inTheBook({ ...ADA, x25519_recipient: TWO });
    expect(addresses()).toEqual([[TWO, null]]);
    expect(form().offer).toBeNull();
    expect(news()).toEqual([['Ada', false]]);
  });

  it('is one recipient also when that address had been pasted, and that stays', async () => {
    form().addRecipient(TWO);
    inTheBook({ ...ADA, x25519_recipient: TWO, xwing_recipient: PQC });
    const sealedTo = () => [0, 1].map((group) => form().paramsForGroup(group)?.recipients);
    form().setSchemePreference('x25519');
    expect(sealedTo()).toEqual([[TWO], undefined]);
    // There would be another record for them, and another price.
    form().setSchemePreference('mlkem768x25519');
    expect(sealedTo()).toEqual([[PQC], undefined]);

    let saved: unknown;
    answer({ draft_save: ({ fields }) => ((saved = fields), null) });
    expect(await form().saveDraft()).toBe(true);
    answer({ draft_load: () => ({ fields: saved, files: [], publication_id: null }) });
    form().reset();
    expect(await form().loadDraft('d')).toBe('opened');
    // It is the user who takes it out, and not the next change of the contact.
    inTheBook(ADA);
    expect(addresses()).toEqual([
      [ONE, null],
      [TWO, null],
    ]);
  });

  it('keeps the one the user has added for this record only', () => {
    form().attachRecipientAddress(form().recipients[0]!.id, PQC);
    inTheBook({ ...ADA, x25519_recipient: TWO });
    expect(addresses()).toEqual([[TWO, PQC]]);
  });

  it('is what the recipient of an older draft is sealed to', async () => {
    draftFor({ classical: TWO, post_quantum: null });
    expect(await form().loadDraft('d')).toBe('opened');
    expect(addresses()).toEqual([[ONE, null]]);
    expect(news()).toEqual([['Ada', false]]);
  });

  it('is what is composed for them after it was taken back', () => {
    form().reset();
    const { setAside } = form();
    inTheBook({ ...ADA, x25519_recipient: TWO });
    form().takeBack(setAside!);
    expect(addresses()).toEqual([[TWO, null]]);
  });

  it('is not what is being published, but what is composed on when that came to nothing', async () => {
    const publishing = deferred<unknown>();
    answer({ publish_submit: () => publishing.promise });
    await price();
    const published = form().publish('offer-1', null);
    inTheBook({ ...ADA, x25519_recipient: TWO });
    expect(addresses()).toEqual([[ONE, null]]);
    publishing.reject({ code: 'provider-unreachable', message: 'x' });
    await published;
    expect(form().publicationId).toBeNull();
    expect(addresses()).toEqual([[TWO, null]]);
  });
});

describe('an address the contact has no more', () => {
  it('is not taken from an older draft', async () => {
    inTheBook({ ...ADA, x25519_recipient: null, xwing_recipient: PQC });
    draftFor({ classical: ONE, post_quantum: null });
    expect(await form().loadDraft('d')).toBe('opened');
    expect(addresses()).toEqual([[null, PQC]]);
    expect(news()).toEqual([['Ada', false]]);
  });

  it('is not sealed to after a publish that came to nothing', async () => {
    const publishing = deferred<unknown>();
    answer({ publish_submit: () => publishing.promise });
    await price();
    const published = form().publish('offer-1', null);
    inTheBook({ ...ADA, x25519_recipient: null, xwing_recipient: PQC });
    publishing.reject({ code: 'provider-unreachable', message: 'x' });
    await published;
    expect(addresses()).toEqual([[null, PQC]]);
  });

  it('stays in the draft if the user has added it for this record', async () => {
    form().attachRecipientAddress(form().recipients[0]!.id, PQC);
    let saved: unknown;
    answer({ draft_save: ({ fields }) => ((saved = fields), null) });
    expect(await form().saveDraft()).toBe(true);
    answer({ draft_load: () => ({ fields: saved, files: [], publication_id: null }) });
    form().reset();
    expect(await form().loadDraft('d')).toBe('opened');
    expect(addresses()).toEqual([[ONE, PQC]]);
    // And is the contact's own once the address book has one.
    inTheBook({ ...ADA, xwing_recipient: PQC });
    inTheBook(ADA);
    expect(addresses()).toEqual([[ONE, null]]);
  });
});

describe('a contact who has no address any more', () => {
  it('is no recipient, and the user is told until they choose them again', () => {
    inTheBook({ ...ADA, x25519_recipient: null });
    expect(addresses()).toEqual([]);
    expect(news()).toEqual([['Ada', true]]);
    inTheBook(ADA);
    form().addContactRecipient(ADA);
    expect(news()).toEqual([]);
  });

  it('is one still by the address the user has added for this record', () => {
    form().attachRecipientAddress(form().recipients[0]!.id, PQC);
    inTheBook({ ...ADA, x25519_recipient: null });
    expect(addresses()).toEqual([[null, PQC]]);
    expect(news()).toEqual([['Ada', false]]);
  });
});

it('another name changes neither the price nor the address', async () => {
  await price();
  inTheBook({ ...ADA, label: 'Ada L.' });
  expect(form().recipients[0]?.label).toBe('Ada L.');
  expect(form().offer).not.toBeNull();
  expect(news()).toEqual([]);
});

it('a new form has no news of the old one', () => {
  inTheBook({ ...ADA, x25519_recipient: TWO });
  form().reset();
  expect(news()).toEqual([]);
});

describe('an address book that was not read yet', () => {
  it.each(['loading', 'failed'] as const)(
    'keeps a record for one of the contacts from being priced: %s',
    async (phase) => {
      const context = {
        locked: false,
        identitySelected: true,
        gateway: 'ready',
        passphraseReady: true,
        balanceMicros: null,
      } as const;
      useContactsStore.setState({ phase });
      await form().requestQuote('id-1', 'account-1', 'now');
      expect(callsOf('quote_request')).toEqual([]);
      expect(deriveBlockReason(form(), context)?.code).toBe('needs-contacts');
      // Nobody has to know them for a record that is for others, or for all.
      form().setSealMode('hashes-only');
      expect(form().paramsForGroup(0)).not.toBeNull();
      form().setSealMode('people');
      inTheBook(ADA);
      expect(form().paramsForGroup(0)?.recipients).toEqual([ONE]);
    },
  );
});

describe('two contacts with an address in common', () => {
  const BEN = {
    ...ADA,
    ed25519_pub: 'b2'.repeat(32),
    label: 'Ben',
    x25519_recipient: TWO,
    xwing_recipient: PQC,
  };
  const labels = () => form().recipients.map(({ label }) => label);

  it('are both recipients still when one of them gets the address of the other', () => {
    inTheBook(ADA, BEN);
    form().addContactRecipient(BEN);
    inTheBook({ ...ADA, x25519_recipient: TWO }, BEN);
    expect(labels()).toEqual(['Ada', 'Ben']);
  });

  it('are both chosen, and both in a draft', async () => {
    const other = { ...BEN, x25519_recipient: ONE };
    inTheBook(ADA, other);
    form().addContactRecipient(other);
    expect(labels()).toEqual(['Ada', 'Ben']);
    let saved: unknown;
    answer({ draft_save: ({ fields }) => ((saved = fields), null) });
    expect(await form().saveDraft()).toBe(true);
    answer({ draft_load: () => ({ fields: saved, files: [], publication_id: null }) });
    form().reset();
    expect(await form().loadDraft('d')).toBe('opened');
    expect(labels()).toEqual(['Ada', 'Ben']);
  });
});
