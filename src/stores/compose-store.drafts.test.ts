// Drafts of what is composed.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import type { DraftContentDto_Serialize, DraftFieldsDto_Serialize } from '../bindings';
import { attach } from '../test-support/composing';
import { answer, callsOf, deferred, listenerCount, playCore, say } from '../test-support/core';
import { chosen, chosenBefore, offerDto, publishedDto } from '../test-support/publishing';
import { useActiveIdentityStore } from './active-identity-store';
import { useComposeStore } from './compose-store';
import { useContactsStore } from './contacts-store';
import { usePublicationsStore } from './publications-store';

const CLASSICAL = 'age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqclassical';
const PQC = 'age1pqc1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpqc';

const ADA = {
  ed25519_pub: 'a1'.repeat(32),
  label: 'Ada',
  fingerprint: 'AAAA',
  x25519_recipient: CLASSICAL,
  xwing_recipient: PQC,
  verified_via: null,
  verified_at: null,
  notes: null,
  added_at: '1760000000',
};

const form = () => useComposeStore.getState();
const names = () => form().files.map(({ name }) => name);

type Saving = { id: string; fields: DraftFieldsDto_Serialize };
const saved = () => callsOf('draft_save') as Saving[];

// The drafts of the core.
let drafts: Map<string, DraftFieldsDto_Serialize>;

function contentOf(
  id: string,
  publication_id: string | null = null,
): DraftContentDto_Serialize | null {
  const fields = drafts.get(id);
  return fields === undefined ? null : { ...contentFor(fields), publication_id };
}

function contentFor(fields: DraftFieldsDto_Serialize): DraftContentDto_Serialize {
  const files = chosenBefore([...fields.files, ...fields.merkle.files]);
  return { fields, files, publication_id: null, updated_at: '1760000000' };
}

function fieldsOf(overrides: Partial<DraftFieldsDto_Serialize> = {}): DraftFieldsDto_Serialize {
  return {
    files: [],
    merkle: { is_on: false, text: '', hash_each_line: false, upload_manifest: true, files: [] },
    mode: 'public',
    seal_to_self: true,
    recipients: [],
    scheme_preference: 'mlkem768x25519',
    sign: false,
    author: null,
    supersedes_tx: null,
    ...overrides,
  };
}

function draft(id: string, overrides: Partial<DraftFieldsDto_Serialize> = {}): void {
  drafts.set(id, fieldsOf(overrides));
}

beforeEach(() => {
  useComposeStore.setState({ publishInFlight: false, draftSaveInFlight: false });
  form().reset();
  usePublicationsStore.setState({ unfinished: [] });
  useActiveIdentityStore.setState({ activeIdentityId: 'me' });
  useContactsStore.setState({ contacts: [], phase: 'loading' });
  drafts = new Map();
  playCore({
    hash_file: () => ({ sha256_hex: 'c'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' }),
    draft_list: () => [],
    draft_save: ({ id, fields }: Saving) => void drafts.set(id, fields),
    draft_load: ({ id }: { id: string }) => contentOf(id),
    draft_delete: ({ id }: { id: string }) => void drafts.delete(id),
  });
});

describe('a saved draft', () => {
  it.each([
    ['public', () => form().setSealMode('public')],
    ['only hashes', () => form().setSealMode('hashes-only')],
    ['with a passphrase', () => form().setSealMode('passphrase')],
    [
      'for the author alone, in the classical scheme',
      () => {
        form().setSealMode('people');
        form().setSchemePreference('x25519');
      },
    ],
    [
      'for others and not for the author',
      () => {
        form().setSealMode('people');
        form().setSealToSelf(false);
        form().addRecipient(PQC);
        form().addRecipient(CLASSICAL);
      },
    ],
    [
      'for a contact who has an address of each scheme',
      () => {
        form().setSealMode('people');
        form().addContactRecipient(ADA);
      },
    ],
    [
      'for people, while something else is chosen',
      () => {
        form().setSealMode('people');
        form().addRecipient(CLASSICAL);
        form().setSealToSelf(false);
        form().setSealMode('public');
      },
    ],
    [
      'unsigned, in the place of another record',
      () => {
        form().setSupersedesTx('ab'.repeat(32));
        form().setSign(false);
      },
    ],
    [
      'with a Merkle batch of files and lines and a private list',
      () => {
        form().setMerkleEnabled(true);
        form().addMerkleFiles([chosen('leaf.bin')]);
        form().setMerkleLeavesText('d'.repeat(64));
        form().setMerkleUploadManifest(false);
      },
    ],
    [
      'with lines that are to be hashed, each as it stands',
      () => {
        form().setMerkleEnabled(true);
        form().setHashEachLine(true);
        form().setMerkleLeavesText('  one \n\ntwo\t\n');
      },
    ],
    [
      'with lines that are left out for now, and are no hashes yet',
      () => {
        form().setMerkleEnabled(true);
        form().setMerkleLeavesText('half a ha');
        form().setMerkleEnabled(false);
      },
    ],
  ])('opens as what was composed: %s', async (_, compose) => {
    form().addFiles([chosen('a.pdf'), chosen('b.pdf')]);
    compose();
    await vi.waitFor(() => expect(form().files.every((f) => f.status === 'done')).toBe(true));
    const what = () => {
      const { files, merkleFiles, recipients, ...rest } = form();
      const { sealMode, sealToSelf, schemePreference, sign, supersedesTx } = rest;
      const { merkleEnabled, merkleLeavesText, hashEachLine, merkleUploadManifest } = rest;
      return {
        files: files.map(({ name, status }) => [name, status]),
        merkleFiles: merkleFiles.map(({ name, status }) => [name, status]),
        recipients: recipients.map(({ id: _, ...recipient }) => recipient),
        ...{ sealMode, sealToSelf, schemePreference, sign, supersedesTx },
        ...{ merkleEnabled, merkleLeavesText, hashEachLine, merkleUploadManifest },
      };
    };
    const before = what();

    await form().saveDraft();
    const { draftId } = form();
    form().reset();
    await expect(form().loadDraft(draftId!)).resolves.toBe('opened');
    await vi.waitFor(() => expect(what()).toEqual(before));
    expect(form().draftId).toBe(draftId);
  });

  it('keeps which files are leaves, and lets the core read them again', async () => {
    form().setSealMode('public');
    form().setMerkleEnabled(true);
    form().addMerkleFiles([chosen('leaf.bin')]);
    await vi.waitFor(() => expect(form().merkleFiles[0]?.status).toBe('done'));
    await form().saveDraft();
    // No digest is among the lines: the file may be another by then.
    expect(saved()[0]?.fields.merkle).toMatchObject({ files: [chosen('leaf.bin').id], text: '' });

    answer({
      hash_file: () => ({ sha256_hex: 'e'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '2' }),
    });
    await form().loadDraft(form().draftId!);
    await vi.waitFor(() =>
      expect(form().paramsForGroup(0)?.merkle?.files).toEqual(['e'.repeat(64)]),
    );
  });

  it('is one draft, also when it is not known whether it was saved', async () => {
    let isFirst = true;
    answer({
      draft_save: () => {
        if (!isFirst) return null;
        isFirst = false;
        // The core may have written it before the answer was lost.
        throw new Error('the answer is lost');
      },
    });
    form().addFiles([chosen('a.pdf')]);
    await expect(form().saveDraft()).resolves.toBe(false);
    expect(form().draftSaveInFlight).toBe(false);
    await expect(form().saveDraft()).resolves.toBe(true);
    expect(saved()).toHaveLength(2);
    expect(new Set(saved().map(({ id }) => id)).size).toBe(1);
  });

  it('is saved once at a time', async () => {
    const end = deferred<null>();
    answer({ draft_save: () => end.promise });
    form().addFiles([chosen('a.pdf')]);
    const saving = form().saveDraft();
    await form().saveDraft();
    end.resolve(null);
    await saving;
    expect(saved()).toHaveLength(1);
    expect(form().draftSaveInFlight).toBe(false);
  });

  it.each([
    ['another draft is opened', () => form().loadDraft('opened'), 'opened'],
    ['the form is cleared', () => form().reset(), null],
  ])('belongs to what was composed, and not to what follows: %s', async (_, replace, id) => {
    draft('opened', { files: [chosen('opened.bin').id] });
    const end = deferred<null>();
    answer({ draft_save: () => end.promise });
    form().addFiles([chosen('a.pdf')]);
    const saving = form().saveDraft();
    await vi.waitFor(() => expect(saved()).toHaveLength(1));
    const replacing = replace();
    end.resolve(null);
    await Promise.all([saving, replacing]);
    expect(form().draftId).toBe(id);
  });

  it('is there or not by what was asked last, a save or a deletion', async () => {
    const ends: Array<() => void> = [];
    answer({
      draft_save: async ({ id, fields }: Saving) => {
        await new Promise<void>((resolve) => ends.push(resolve));
        drafts.set(id, fields);
      },
    });
    form().addFiles([chosen('a.pdf')]);
    const save = form().saveDraft();
    const deletion = form().deleteDraft(form().draftId!);
    await vi.waitFor(() => expect(ends).toHaveLength(1));
    ends[0]!();
    await Promise.all([save, deletion]);
    expect(drafts.size).toBe(0);

    // What the form still holds may be saved after all, as the one draft of it.
    const again = form().saveDraft();
    await vi.waitFor(() => expect(ends).toHaveLength(2));
    ends[1]!();
    await again;
    expect([...drafts.keys()]).toEqual([form().draftId]);
  });

  it('is saved as itself when it had to wait, whatever is open by then', async () => {
    const end = deferred<null>();
    answer({ draft_delete: () => end.promise });
    form().addFiles([chosen('a.pdf')]);
    useComposeStore.setState({ draftId: 'draft-1' });
    const deletion = form().deleteDraft('another');
    const save = form().saveDraft();
    form().reset();
    useComposeStore.setState({ draftId: 'draft-2' });
    end.resolve(null);
    await Promise.all([deletion, save]);
    expect(saved().map(({ id }) => id)).toEqual(['draft-1']);
  });
});

describe('opening a draft', () => {
  it('shows the one that was opened last', async () => {
    draft('old', { files: [chosen('old.bin').id] });
    draft('new', { files: [chosen('new.bin').id] });
    const slow = deferred<unknown>();
    answer({
      draft_load: ({ id }: { id: string }) => (id === 'old' ? slow.promise : contentOf(id)),
    });
    const both = [form().loadDraft('old'), form().loadDraft('new')];
    slow.resolve(contentOf('old'));
    await expect(Promise.all(both)).resolves.toEqual(['overtaken', 'opened']);
    expect(form().draftId).toBe('new');
    expect(names()).toEqual(['new.bin']);
  });

  it.each([
    ['the user has gone on composing', () => form().setSupersedesTx('ab'.repeat(32))],
    ['the form was cleared', () => form().reset()],
  ])('changes nothing when %s meanwhile', async (_, goOn) => {
    draft('old', { files: [chosen('old.bin').id] });
    const slow = deferred<unknown>();
    answer({ draft_load: () => slow.promise });
    form().addFiles([chosen('mine.bin')]);
    const opening = form().loadDraft('old');
    goOn();
    const before = names();
    slow.resolve(contentOf('old'));
    await expect(opening).resolves.toBe('overtaken');
    expect(form().draftId).toBeNull();
    expect(names()).toEqual(before);
  });

  it('does not take the place of what is published meanwhile', async () => {
    draft('old', { files: [chosen('old.bin').id] });
    const slow = deferred<unknown>();
    const end = deferred<unknown>();
    answer({
      draft_load: () => slow.promise,
      quote_request: () => offerDto('offer'),
      publish_submit: () => end.promise,
      publications_list: () => [],
    });
    form().setSealMode('public');
    await attach('mine.bin');
    await form().requestQuote('id-1', 'account-1', 'now');
    const opening = form().loadDraft('old');
    const publishing = form().publish('offer', null);
    slow.resolve(contentOf('old'));
    await expect(opening).resolves.toBe('overtaken');
    expect(names()).toEqual(['mine.bin']);
    end.resolve([]);
    await publishing;
  });

  it('opens a draft as it was saved last, also when the save is still on its way', async () => {
    const end = deferred<null>();
    answer({
      draft_save: async ({ id, fields }: Saving) => {
        await end.promise;
        drafts.set(id, fields);
      },
    });
    form().addFiles([chosen('a.pdf')]);
    const saving = form().saveDraft();
    const opening = form().loadDraft(form().draftId!);
    end.resolve(null);
    await saving;
    await expect(opening).resolves.toBe('opened');
    expect(names()).toEqual(['a.pdf']);
  });

  it('says that there is none any more', async () => {
    form().addFiles([chosen('mine.bin')]);
    await expect(form().loadDraft('gone')).resolves.toBe('gone');
    expect(names()).toEqual(['mine.bin']);
  });

  it('does not sign for the user who had turned that off', async () => {
    // Entering a transaction turns signing on. Opening a draft is not entering.
    draft('d', { supersedes_tx: 'ab'.repeat(32), sign: false });
    await form().loadDraft('d');
    expect(form()).toMatchObject({ supersedesTx: 'ab'.repeat(32), sign: false });
  });

  it('stays when it cannot be read, for then nobody could have it back', async () => {
    draft('d');
    answer({
      draft_load: () => {
        throw { code: 'db-error', message: 'x' };
      },
    });
    await form().deleteDraft('d');
    expect(callsOf('draft_delete')).toEqual([]);
  });

  it('has one entry for an address, however it is written', async () => {
    const someone = { post_quantum: null, added: [], label: null, signing_key: null };
    draft('d', {
      mode: 'people',
      recipients: [
        { ...someone, classical: CLASSICAL },
        { ...someone, classical: CLASSICAL.toUpperCase() },
      ],
    });
    await form().loadDraft('d');
    expect(form().recipients.map(({ classical }) => classical)).toEqual([CLASSICAL]);
  });

  it('finds the publication it has already become', async () => {
    draft('d', { files: [chosen('a.pdf').id] });
    answer({ draft_load: () => contentOf('d', 'p') });
    await form().loadDraft('d');
    expect(form().publicationId).toBe('p');
  });
});

describe('what was being composed', () => {
  const setAside = () => form().setAside;

  it.each([
    ['the form is emptied', () => form().reset()],
    ['a reply is begun', () => form().prefillReply(ADA)],
    ['a record is to be replaced', () => form().prefillSupersede('ab'.repeat(32))],
    ['a draft is opened', () => form().loadDraft('other')],
  ])('can be had back when %s', async (_, replace) => {
    draft('other', { files: [chosen('other.bin').id] });
    form().setSealMode('people');
    form().addRecipient(PQC);
    form().addFiles([chosen('mine.bin')]);
    await replace();
    expect(names()).not.toContain('mine.bin');

    expect(form().takeBack(setAside()!)).toBe(true);
    expect(names()).toEqual(['mine.bin']);
    expect(form().recipients.map(({ pqc }) => pqc)).toEqual([PQC]);
    // It was still being read when it was set aside.
    await vi.waitFor(() => expect(form().files[0]?.status).toBe('done'));
  });

  it('is set aside only when it is saved nowhere', async () => {
    form().setSealMode('public');
    form().reset();
    expect(setAside()).toBeNull();

    form().addFiles([chosen('mine.bin')]);
    await form().saveDraft();
    const { draftId } = form();
    form().reset();
    expect(setAside()).toBeNull();

    await form().loadDraft(draftId!);
    form().reset();
    expect(setAside()).toBeNull();

    await form().loadDraft(draftId!);
    form().addFiles([chosen('one-more.bin')]);
    form().reset();
    expect(setAside()).not.toBeNull();

    await form().loadDraft(draftId!);
    await form().deleteDraft(draftId!);
    form().reset();
    expect(setAside()).not.toBeNull();
  });

  it('comes back without taking what was begun since', () => {
    form().addFiles([chosen('mine.bin')]);
    form().reset();
    const first = setAside()!;
    form().addFiles([chosen('since.bin')]);
    expect(form().takeBack(first)).toBe(true);
    expect(names()).toEqual(['mine.bin']);
    expect(form().takeBack(setAside()!)).toBe(true);
    expect(names()).toEqual(['since.bin']);
  });

  it('comes back with whom it was to be published as', () => {
    form().addFiles([chosen('mine.bin')]);
    form().reset();
    const mine = setAside()!;
    form().chooseAuthor('another');
    form().addFiles([chosen('other.bin')]);
    const active = () => useActiveIdentityStore.getState().activeIdentityId;
    form().takeBack(mine);
    expect(active()).toBe('me');
    form().takeBack(setAside()!);
    expect(active()).toBe('another');
  });

  it('does not come back into a form that is being published', () => {
    form().addFiles([chosen('mine.bin')]);
    form().reset();
    form().addFiles([chosen('other.bin')]);
    useComposeStore.setState({ publishInFlight: true });
    expect(form().takeBack(setAside()!)).toBe(false);
    expect(names()).toEqual(['other.bin']);
  });
});

describe('whom a draft is to be published as', () => {
  it('is whoever was chosen when it was saved, and they are so everywhere', async () => {
    form().addFiles([chosen('a.pdf')]);
    await form().saveDraft();
    expect(saved()[0]?.fields.author).toEqual({ identity: 'me' });
    form().chooseAuthor('another');
    await form().loadDraft(form().draftId!);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe('me');
  });

  it('is nobody when they are gone, and is remembered until another one is chosen', async () => {
    const gone = 'ab'.repeat(32);
    draft('d', { author: { gone } });
    await form().loadDraft('d');
    expect(form().goneAuthor).toBe(gone);
    await form().saveDraft();
    expect(saved().at(-1)?.fields.author).toEqual({ gone });
    form().chooseAuthor('another');
    expect(form().goneAuthor).toBeNull();
    await form().saveDraft();
    expect(saved().at(-1)?.fields.author).toEqual({ identity: 'another' });
  });
});

describe('a contact who was deleted', () => {
  const OTHER = 'age1pqc1other';

  it('is no recipient any more, once the address book was read', () => {
    useContactsStore.setState({ contacts: [ADA], phase: 'ready' });
    form().setSealMode('people');
    form().addContactRecipient(ADA);
    form().addRecipient(OTHER);
    useContactsStore.setState({ contacts: [], phase: 'loading' });
    expect(form().recipients).toHaveLength(2);
    useContactsStore.setState({ phase: 'ready' });
    expect(form().recipients.map(({ pqc }) => pqc)).toEqual([OTHER]);
    expect(form().readdressed).toMatchObject([{ label: ADA.label, isGone: true }]);
  });
});

describe('what was composed when the app was closed', () => {
  afterEach(() => void vi.useRealTimers());

  type Kept = { draft_id: string | null; fields: DraftFieldsDto_Serialize } | null;
  const all = () =>
    (callsOf('composition_keep') as { composition: Kept }[]).map((call) => call.composition);
  const kept = () => all().at(-1);
  // The store is that of an app that has just begun.
  const begin = async (content: unknown = null) => {
    vi.resetModules();
    answer({ composition_kept: () => content });
    const { useComposeStore: store } = await import('./compose-store');
    const stop = store.getState().follow();
    await vi.waitFor(() => expect(callsOf('composition_kept')).toHaveLength(1));
    return { form: store.getState, set: store.setState, stop };
  };

  it('is there again, as something that is saved nowhere', async () => {
    const fields = fieldsOf({ files: [chosen('a.pdf').id], mode: 'hashes-only' });
    const content = contentFor(fields);
    const app = await begin({ draft_id: 'd', content });
    await vi.waitFor(() => expect(app.form().files.map(({ name }) => name)).toEqual(['a.pdf']));
    expect(app.form()).toMatchObject({ draftId: 'd', sealMode: 'hashes-only', setAside: null });
    app.form().reset();
    expect(app.form().setAside).not.toBeNull();
    app.stop();
  });

  it('is not that draft any more when that one is being published', async () => {
    const content = {
      ...contentFor(fieldsOf({ files: [chosen('a.pdf').id] })),
      publication_id: 'p',
    };
    const app = await begin({ draft_id: 'd', content });
    await vi.waitFor(() => expect(app.form().files).toHaveLength(1));
    expect(app.form()).toMatchObject({ draftId: null, publicationId: null });
    app.stop();
  });

  it('is written down while the user goes on typing', async () => {
    const app = await begin();
    vi.useFakeTimers();
    app.form().setMerkleEnabled(true);
    for (let i = 1; i <= 50; i += 1) {
      app.form().setMerkleLeavesText('x'.repeat(i));
      await vi.advanceTimersByTimeAsync(100);
    }
    const length = kept()?.fields.merkle.text.length ?? 0;
    expect(length).toBeGreaterThan(35);
    expect(all().length).toBeLessThan(7);
    app.stop();
  });

  it('is gone at once when the user has put it away', async () => {
    const app = await begin();
    vi.useFakeTimers();
    app.form().addFiles([chosen('a.pdf')]);
    await pause();
    app.form().reset();
    await vi.advanceTimersByTimeAsync(0);
    expect(kept()).toBeNull();
    app.stop();
  });

  it('is not put back by what was on its way when it is published', async () => {
    const app = await begin();
    const keeping = deferred<unknown>();
    answer({
      composition_keep: () => keeping.promise,
      quote_request: () => offerDto('offer-1'),
      publish_submit: () => [publishedDto('poe-1')],
    });
    app.form().setSealMode('hashes-only');
    app.form().addFiles([chosen('a.pdf')]);
    await vi.waitFor(() => expect(app.form().files[0]?.status).toBe('done'));
    await app.form().requestQuote('me', 'account-1', 'now');
    await vi.waitFor(() => expect(all()).toHaveLength(1), { timeout: 3000 });
    const publishing = app.form().publish('offer-1', null);
    await new Promise((resolve) => setTimeout(resolve));
    expect(callsOf('publish_submit')).toEqual([]);
    keeping.resolve(null);
    await publishing;
    expect(callsOf('publish_submit')).toHaveLength(1);
    app.stop();
  });

  // The user pauses, and it is written down.
  const pause = () => vi.advanceTimersByTimeAsync(2000);

  it('is what was composed last, and nothing once that is saved, empty or published', async () => {
    const app = await begin();
    vi.useFakeTimers();
    app.form().addFiles([chosen('a.pdf')]);
    app.form().setSupersedesTx('ab');
    await pause();
    expect(kept()?.fields.supersedes_tx).toBe('ab');
    expect(all().filter((one) => one !== null)).toHaveLength(1);
    await app.form().saveDraft();
    await pause();
    expect(kept()).toBeNull();

    app.form().setSupersedesTx('abc');
    await pause();
    expect(kept()?.draft_id).toBe(app.form().draftId);
    app.form().reset();
    await pause();
    expect(kept()).toBeNull();

    app.form().addFiles([chosen('b.pdf')]);
    await pause();
    expect(kept()?.fields.files).toEqual([chosen('b.pdf').id]);
    app.set({ publicationId: 'p' });
    await pause();
    expect(kept()).toBeNull();
    // Nothing came of it.
    app.set({ publicationId: null });
    await pause();
    expect(kept()?.fields.files).toEqual([chosen('b.pdf').id]);
    app.stop();
  });

  it('is written down again when that failed', async () => {
    const app = await begin();
    vi.useFakeTimers();
    answer({ composition_keep: () => Promise.reject({ code: 'db-error', message: 'x' }) });
    app.form().addFiles([chosen('a.pdf')]);
    await pause();
    const tries = all().length;
    expect(tries).toBeGreaterThan(0);
    answer({ composition_keep: () => null });
    await pause();
    expect(all()).toHaveLength(tries + 1);
    await pause();
    expect(all()).toHaveLength(tries + 1);
    app.stop();
  });
});

describe('files that come from elsewhere in the app', () => {
  it('are added to what is composed', () => {
    form().addFiles([chosen('a.bin')]);
    expect(form().composeOf([chosen('b.bin')])).toBe(true);
    expect(names()).toEqual(['a.bin', 'b.bin']);
  });

  it('begin a new record when the last one is published', () => {
    form().addFiles([chosen('a.bin')]);
    useComposeStore.setState({
      publicationId: 'p',
      published: [{ record: publishedDto('poe-1'), kem: null }],
    });
    expect(form().composeOf([chosen('b.bin')])).toBe(true);
    expect(form()).toMatchObject({ publicationId: null, published: [], setAside: null });
    expect(names()).toEqual(['b.bin']);
  });

  it.each([
    ['is under way', { publishInFlight: true }],
    ['waits to be continued', { publicationId: 'p' }],
  ])('do not get into a publication that %s', (_, state) => {
    form().addFiles([chosen('a.bin')]);
    useComposeStore.setState(state);
    expect(form().composeOf([chosen('b.bin')])).toBe(false);
    expect(names()).toEqual(['a.bin']);
  });
});

describe('a backup that brings a publication of the open draft', () => {
  const restored = async (): Promise<() => void> => {
    draft('d', { mode: 'hashes-only' });
    await form().loadDraft('d');
    const stop = form().follow();
    await vi.waitFor(() => expect(listenerCount('archive-taken')).toBe(1));
    answer({ draft_load: ({ id }: { id: string }) => contentOf(id, 'p') });
    return stop;
  };

  it('keeps it from being published a second time', async () => {
    const stop = await restored();
    say('archive-taken');
    await vi.waitFor(() => expect(form().publicationId).toBe('p'));
    stop();
  });

  it('leaves what the user has changed since, as something of its own', async () => {
    const stop = await restored();
    form().setSealMode('public');
    say('archive-taken');
    await vi.waitFor(() => expect(form().draftId).toBeNull());
    expect(form().publicationId).toBeNull();
    expect(form().sealMode).toBe('public');
    stop();
  });
});

it('a file that is chosen again takes the place of the one that cannot be read', async () => {
  const [first, lost, last] = ['one.bin', 'two.bin', 'three.bin'].map(chosen);
  draft('d', { files: [first!.id, lost!.id, last!.id] });
  const hashes = { sha256_hex: 'c'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' };
  answer({
    hash_file: ({ file }: { file: number }) =>
      file === lost!.id ? Promise.reject({ code: 'file-unavailable', message: 'x' }) : hashes,
  });
  const states = () => form().files.map(({ id, status }) => [id, status]);
  expect(await form().loadDraft('d')).toBe('opened');
  await vi.waitFor(() => expect(states()[1]).toEqual([lost!.id, 'error']));

  form().addFiles([{ ...lost!, id: 900, folder: '/home/ada/new' }]);
  await vi.waitFor(() =>
    expect(states()).toEqual([
      [first!.id, 'done'],
      [900, 'done'],
      [last!.id, 'done'],
    ]),
  );
  // One that can be read stays, for two files can have one name.
  form().addFiles([{ ...first!, id: 901, folder: '/home/ada/new' }]);
  expect(form().files.map(({ id }) => id)).toEqual([first!.id, 900, last!.id, 901]);
});
