// Composer store: the record being built, its price, and the drafts.
//
// The record model (mirrors the web composer):
//   • CONTENT is N FILE items. To publish only a fingerprint, attach a file and
//     pick the "hashes only" privacy mode (the file is hashed on-device and its
//     bytes are never uploaded).
//   • A MERKLE batch is an additive top-level peer, combinable with the files.
//     Its leaves are attached FILES (each hashed in the core; the sha2-256
//     digest is the leaf) followed by the typed textarea lines.
//   • SEALING is a single MODE — `public` | `people` (recipient keys)
//     | `passphrase` — plus a `sealToSelf` flag that is meaningful only in
//     mode `people` (a self copy is one more wrap slot on the same record).
//     A radio-shaped mode makes the backend-rejected recipient+passphrase
//     combination unrepresentable instead of setter-enforced. Sealing applies
//     to file content only; a sealed record carries N file items (each its
//     own envelope), just like a public N-file record.
//   • How many records it takes is up to the KEM plan: recipients that share a scheme
//     get one, a mixed selection gets one for each scheme. They are priced together and
//     confirmed with one press.
//
// What holds here:
//   • NO secrets in state. Recipients are public `age…` strings. The sealing passphrase
//     goes straight from its field to the core, as an argument of `publish`.
//   • A file is known by the number the core gave it when the user chose it. The window
//     has neither its path nor its bytes.
//   • A price is never made up. Whatever changes what is priced voids the price, and
//     what the user confirms is the number of an offer the core has kept.
//   • What was confirmed belongs to the core from then on (see `publications-store`).
//     The form is out of reach until that is over, and a lock of the vault changes
//     nothing about it.

import { create } from 'zustand';

import type {
  ChosenFileDto,
  ComposeParamsDto_Deserialize,
  ContactDto_Serialize,
  DraftAuthorDto,
  DraftContentDto_Serialize,
  DraftDto,
  DraftFieldsDto_Deserialize,
  DraftMode,
  DraftRecipient_Serialize,
  IpcErrorCode,
  MerkleBatchDto,
  OfferDto_Serialize,
  PublishedDto_Serialize,
  SavedDto_Serialize,
} from '../bindings';
import { commands, events } from '../bindings';
import { isErr, isOk, latest, listening, oneAtATime, settled } from '../lib/ipc';
import {
  asInTheBook,
  canonicalAddress,
  classifyRecipient,
  groupByKem,
  hasAddress,
  hasSameAddresses,
  type Kem,
  type RecipientEntry,
} from '../lib/recipients';
import { isBelow } from '../lib/money';
import { txHashIn } from '../lib/tx-hash';
import { useActiveIdentityStore } from './active-identity-store';
import { attachFiles, isNotRead, type AttachedFile, type AttachedList } from './attached-files';
import { useContactsStore } from './contacts-store';
import { isUnfinished, usePublicationsStore } from './publications-store';

// `unavailable` is when there is no price now and there may be one in a moment; `error`,
// when there is none for what is composed.
export type QuoteStatus = 'idle' | 'loading' | 'ready' | 'unavailable' | 'error';

// How the file content is handled, as a draft has it too. `public` = uploaded in the
// clear; `people` = sealed to recipient keys (plus the optional self copy);
// `passphrase` = sealed to a shared passphrase; `hashes-only` = the file is hashed
// on-device and only its fingerprint is published (nothing is uploaded or encrypted). A
// single enum makes the backend-rejected combinations (recipients+passphrase, or
// encryption+hashes-only) unrepresentable.
export type SealMode = DraftMode;

// A minimal Sent read-model row, fed purely by the `sent-lifecycle-changed`
// firehose.
export interface SentLifecycleRow {
  readonly poe_id: string;
  readonly status: string;
  readonly tx_hash: string | null;
}

// A record that was published, with the scheme it was sealed under if it was sealed to
// recipients: what tells the records of a mixed selection apart.
export interface PublishedRecord {
  readonly record: PublishedDto_Serialize;
  readonly kem: Kem | null;
}

export interface Readdressed {
  readonly ed25519Pub: string;
  readonly label: string;
  readonly isGone: boolean;
}

// What came of opening a draft. `publishing`: the composer is busy with a publication.
// `overtaken`: the user has begun something else meanwhile.
export type DraftOpening = 'opened' | 'publishing' | 'gone' | 'failed' | 'overtaken';

interface ComposeState {
  // ---- Composer fields (all non-secret) ----
  // The attached file items (each hashed in the core).
  files: AttachedFile[];
  // Whether an additive Merkle batch is included.
  merkleEnabled: boolean;
  // Raw multiline text the user types for Merkle leaves; parsed by the core on
  // submit so editing stays natural (one entry per line).
  merkleLeavesText: string;
  // Files attached as Merkle leaves (each hashed in the core; digest = leaf).
  // Ordered before the typed lines in the published leaves-list.
  merkleFiles: AttachedFile[];
  // When true each non-blank Merkle line is UTF-8 → sha2-256 hashed into a leaf;
  // when false each non-blank line must already be a 64-hex digest.
  hashEachLine: boolean;
  // Whether the batch's canonical leaves-list (the "manifest") uploads to Arweave
  // on publish, so anyone with the transaction can fetch which hashes were
  // committed. The root is committed on chain either way; OFF makes the record
  // root-only (the holder keeps the manifest privately — see `saveMerkleManifest`)
  // and bills no leaves-list storage. Default ON (the recommended, provable path).
  merkleUploadManifest: boolean;
  // The sealing mode. The passphrase VALUE never enters the store; it rides
  // `publish` as a transient argument.
  sealMode: SealMode;
  // Local UI acknowledgement of the "this content will be public forever"
  // warning, required to publish while the mode is public (a public record's
  // file bytes go on Arweave in the clear). NEVER persisted to a draft and NEVER
  // a publish param — it is a transient composer gate only, and it resets to
  // false whenever the mode changes (see `setSealMode`).
  publicAck: boolean;
  // Keep a copy the author can open — one more wrap slot on the same record.
  // Meaningful only in mode `people`; default ON (a sender who seals only to
  // recipients can never re-open their own content).
  sealToSelf: boolean;
  // The encryption for the author's copy, and for every recipient who has an address of it.
  schemePreference: Kem;
  recipients: RecipientEntry[];
  // The recipients whose address in the address book has changed since they were chosen, for
  // the user to know before they publish: the record is for the one they have now, or, if
  // they have none, not for them any more.
  readdressed: readonly Readdressed[];
  sign: boolean;
  // The signing key of the identity it was to be published as, when that is not in the vault
  // any more. Until the user has chosen another one it is to be published as nobody.
  goneAuthor: string | null;
  supersedesTx: string;

  // ---- Quote ----
  // What everything composed here would cost, for the user to confirm. The core keeps it
  // under its id, together with what was priced.
  offer: OfferDto_Serialize | null;
  // When it came, by the clock of this device.
  offeredAt: number;
  quoteStatus: QuoteStatus;
  // Why there is no price.
  quoteError: IpcErrorCode | null;
  // Rises whenever what is priced changes, so that it has to be priced anew.
  priced: number;
  // The circumstances the price was asked for under, null while none was.
  pricedUnder: string | null;

  // ---- Publish ----
  // Whether the core is publishing what is composed here. Until it is over nothing here
  // can be changed.
  publishInFlight: boolean;
  // The publication that what is composed here has become. It stays when that is not
  // finished, for the same must not be published a second time beside it.
  publicationId: string | null;
  // Why the last publish did not go through, when nothing is left of it. `cancelled` when
  // the user did not want it to.
  publishError: IpcErrorCode | null;
  // The records of the publication, once it is finished.
  published: PublishedRecord[];

  // ---- Drafts + the draft currently loaded into the composer ----
  drafts: DraftDto[];
  // `failed` when they could not be read; what is shown then is from before.
  draftsPhase: 'loading' | 'ready' | 'failed';
  // The id under which what the composer holds is saved, from its first save on. It
  // belongs to the contents: whether there is such a draft is up to the core, and a save
  // makes it if there is none.
  draftId: string | null;
  // What was in the form until something else took its place, when that was saved nowhere:
  // for the user to be told of it, and to take it back.
  setAside: ComposedForm | null;
  // Rises whenever another form takes the place of the one that is composed. What was typed
  // for that one and is not kept here, a passphrase, goes with it.
  forms: number;
  // Whether a `saveDraft()` IPC is currently in flight. Publish and Save draft
  // disable while it is true: a save that ends after the publish would leave a draft
  // of what was published.
  draftSaveInFlight: boolean;

  // ---- Minimal Sent read-model (event-fed) ----
  sentByPoeId: Record<string, SentLifecycleRow>;

  // ---- Lifecycle ----
  // Read the drafts, and follow what becomes of what was published, until the returned
  // function is called.
  follow: () => () => void;

  // ---- Composer field setters (each resets the quote so a stale price can
  // never be published; the view re-requests on the next tick) ----
  // Attach files the user chose and have the core read them. One that is attached
  // already is read again: it may have changed since.
  addFiles: (chosen: readonly ChosenFileDto[]) => void;
  removeFile: (id: number) => void;
  setMerkleEnabled: (on: boolean) => void;
  setMerkleLeavesText: (text: string) => void;
  // Attach files as Merkle leaves. Turns hash-each-line off while any file leaf is
  // attached (the wire's single `hash_each_line` flag covers every leaf, so a
  // hashed-text line cannot ride alongside a verbatim file digest).
  addMerkleFiles: (chosen: readonly ChosenFileDto[]) => void;
  removeMerkleFile: (id: number) => void;
  setHashEachLine: (on: boolean) => void;
  setMerkleUploadManifest: (on: boolean) => void;
  // Save the batch's canonical leaves-list manifest to a user-picked file (the
  // private-manifest escape hatch). Builds the same leaves the publish would from
  // the current composer state and hands them to the core, which encodes the
  // canonical CBOR and writes it through the native save dialog. Returns the
  // saved-file summary, or null when there is nothing to save or the save failed.
  saveMerkleManifest: () => Promise<SavedDto_Serialize | null>;
  setSealMode: (mode: SealMode) => void;
  setPublicAck: (on: boolean) => void;
  setSealToSelf: (on: boolean) => void;
  setSchemePreference: (kem: Kem) => void;
  // Add a raw pasted address as its own entry. Refuses a duplicate (the
  // address already held by any entry) — the store is the dedup authority, so
  // no picker path can seal the same address into two wrap slots.
  addRecipient: (address: string) => void;
  // Add ONE entry for an address-book contact, carrying every receive address
  // the contact has (classical and/or post-quantum) plus its display metadata
  // (label + signing key). A contact with no receive address, or one already
  // present (by signing key or any address), is a no-op.
  addContactRecipient: (contact: ContactDto_Serialize) => void;
  removeRecipient: (id: string) => void;
  attachRecipientAddress: (id: string, address: string) => void;
  // Put the contact that was just saved in the place of a pasted address: their name, and
  // their addresses and no others. The entry keeps its row id. One nothing can be sealed to
  // changes nothing.
  upgradeRecipientToContact: (id: string, contact: ContactDto_Serialize) => void;
  setSign: (sign: boolean) => void;
  // Publish as the identity `id`, here and everywhere else.
  chooseAuthor: (id: string) => void;
  setSupersedesTx: (tx: string) => void;
  // Empty the form.
  reset: () => void;
  // Put back what was set aside. What was filled in since is set aside for that. Not while a
  // publish is in flight.
  takeBack: (form: ComposedForm) => boolean;
  // Compose a record of files that came from elsewhere in the app, beside what is composed
  // already. Not while the form is taken by a publication that is not finished.
  composeOf: (chosen: readonly ChosenFileDto[]) => boolean;
  // Atomically prefill the composer as a reply to `contact`: reset the form,
  // seal to `people`, add the contact recipient, and prefer the contact's KEM
  // scheme (post-quantum when they have a hybrid receive address, else
  // classical) — in ONE publish-aware action. Refuses (returns `false`,
  // mutating NOTHING) while a publish is in flight: the in-flight publish owns
  // the singleton composer state, so a reply must never scramble it. Returns
  // `true` when the prefill applied.
  prefillReply: (contact: ContactDto_Serialize) => boolean;
  // Atomically prefill the composer to SUPERSEDE record `tx`: reset the form and
  // set the supersedes-tx (which nudges signing ON via its one-shot empty→
  // non-empty transition, so the replacement is verifiable) — in ONE publish-aware
  // action. Refuses (returns `false`, mutating NOTHING) while a publish is in
  // flight, exactly like `prefillReply`. Returns `true` when the prefill applied.
  prefillSupersede: (tx: string) => boolean;

  // ---- Derived ----
  // One record of what is composed, or null when there is no record of that number.
  // `groupIndex` counts the KEM groups of the recipients; anything else is one record.
  paramsForGroup: (groupIndex: number) => ComposeParamsDto_Deserialize | null;

  // ---- Price ----
  // Void the price, also one that was asked for and is still to come. The field setters
  // do so themselves; the compose surface does when what it was asked for under is not so
  // any more: the `circumstances` of the request, which are the identity, the gateway and
  // the vault.
  invalidateQuote: () => void;
  requestQuote: (identityId: string, account: string, circumstances: string) => Promise<void>;

  // ---- Publish ----
  // Publish what the user confirmed: exactly what the offer of this id was made for,
  // which they were shown. Nothing if there is another offer by now. Resolves when that is
  // over. The passphrase is the one to seal with in that mode, and goes to the core and
  // nowhere else.
  publish: (offerId: string, passphrase: string | null) => Promise<void>;

  // ---- Drafts ----
  refreshDrafts: () => Promise<void>;
  // Resolves to whether it is saved.
  saveDraft: () => Promise<boolean>;
  // Resolves to the way to have the draft again, or to null when it was not deleted.
  deleteDraft: (id: string) => Promise<(() => Promise<boolean>) | null>;
  // Put a draft in the place of what is composed here. Resolves to whether that was done:
  // what the user began to compose while the draft was read stays instead.
  loadDraft: (id: string) => Promise<DraftOpening>;
}

// A fresh composer (the reset/initial shape). Quote + publish state cleared.
function blankComposer(): Pick<
  ComposeState,
  | 'files'
  | 'merkleEnabled'
  | 'merkleLeavesText'
  | 'merkleFiles'
  | 'hashEachLine'
  | 'merkleUploadManifest'
  | 'sealMode'
  | 'publicAck'
  | 'sealToSelf'
  | 'schemePreference'
  | 'recipients'
  | 'readdressed'
  | 'sign'
  | 'goneAuthor'
  | 'supersedesTx'
  | 'offer'
  | 'quoteStatus'
  | 'quoteError'
  | 'pricedUnder'
  | 'publishInFlight'
  | 'publicationId'
  | 'publishError'
  | 'published'
  | 'draftId'
> {
  return {
    files: [],
    merkleEnabled: false,
    merkleLeavesText: '',
    merkleFiles: [],
    hashEachLine: false,
    // Default ON: a public manifest is the recommended, standalone-provable path
    // (a private manifest is an explicit opt-out).
    merkleUploadManifest: true,
    // A fresh composer starts in "encrypt for people" — the first, safe option
    // (public is the deliberate, last option). With `sealToSelf` on by default,
    // this is publishable out of the box as a self-copy; switching to public is
    // an explicit choice gated by the acknowledgement below.
    sealMode: 'people',
    // The public-forever acknowledgement starts unchecked, so a record can never
    // be published in public mode until the user confirms the warning.
    publicAck: false,
    // Default ON so entering "encrypt for people" starts with a self copy —
    // inert until that mode (a public or passphrase record ignores it).
    sealToSelf: true,
    schemePreference: 'mlkem768x25519',
    recipients: [],
    readdressed: [],
    // Signing is on by default: attaching the identity's signature makes a record
    // verifiably attributable, which is the safer, more useful default. It stays
    // optional (the user can turn it off, and a supersede re-nudges it on).
    sign: true,
    goneAuthor: null,
    supersedesTx: '',
    offer: null,
    quoteStatus: 'idle',
    quoteError: null,
    pricedUnder: null,
    publishInFlight: false,
    publicationId: null,
    publishError: null,
    published: [],
    draftId: null,
  };
}

// What the user has filled in, without what came of it. That a public file is meant to be
// public is confirmed anew.
export type ComposedForm = Omit<
  ReturnType<typeof blankComposer>,
  | 'readdressed'
  | 'publicAck'
  | 'offer'
  | 'quoteStatus'
  | 'quoteError'
  | 'pricedUnder'
  | 'publishInFlight'
  | 'publicationId'
  | 'publishError'
  | 'published'
> & {
  // Who it was to be published as.
  readonly author: string | null;
};

function composedForm(s: Omit<ComposedForm, 'author'>): ComposedForm {
  return {
    author: useActiveIdentityStore.getState().activeIdentityId,
    files: s.files,
    merkleEnabled: s.merkleEnabled,
    merkleLeavesText: s.merkleLeavesText,
    merkleFiles: s.merkleFiles,
    hashEachLine: s.hashEachLine,
    merkleUploadManifest: s.merkleUploadManifest,
    sealMode: s.sealMode,
    sealToSelf: s.sealToSelf,
    schemePreference: s.schemePreference,
    recipients: s.recipients,
    sign: s.sign,
    goneAuthor: s.goneAuthor,
    supersedesTx: s.supersedesTx,
    draftId: s.draftId,
  };
}

// Whether the form holds anything that would be a loss.
export function isFilledIn(
  s: Pick<
    ComposedForm,
    'files' | 'merkleFiles' | 'merkleLeavesText' | 'recipients' | 'supersedesTx'
  >,
): boolean {
  return (
    s.files.length > 0 ||
    s.merkleFiles.length > 0 ||
    s.merkleLeavesText.trim().length > 0 ||
    s.recipients.length > 0 ||
    s.supersedesTx.trim().length > 0
  );
}

// A local row id (UI identity only, never key material).
function newLocalId(prefix: string): string {
  return `${prefix}-${Math.random().toString(36).slice(2)}-${Date.now().toString(36)}`;
}

// How many leaves a batch can have.
export const MAX_LEAVES = 1_048_576;

// White space as the core has it, which is not quite what `trim` takes for it.
const DIGEST = /^\p{White_Space}*[0-9a-f]{64}\p{White_Space}*$/iu;
const NOT_BLANK = /\P{White_Space}/u;

interface TypedLeaves {
  readonly count: number;
  // Whether every one of them is a hash.
  readonly areHashes: boolean;
}

let typed: { readonly text: string; readonly leaves: TypedLeaves } = {
  text: '',
  leaves: { count: 0, areHashes: true },
};

// What the typed lines are. The core takes a line that is not blank for a leaf, and so does
// this. There can be a million, and everything that shows the form asks, so a text is gone
// through once.
export function typedLeaves(text: string): TypedLeaves {
  if (typed.text === text) return typed.leaves;
  let count = 0;
  let areHashes = true;
  for (let start = 0; start < text.length;) {
    const end = text.indexOf('\n', start);
    const line = text.slice(start, end === -1 ? undefined : end);
    if (NOT_BLANK.test(line)) {
      count += 1;
      areHashes &&= DIGEST.test(line);
    }
    start = end === -1 ? text.length : end + 1;
  }
  typed = { text, leaves: { count, areHashes } };
  return typed.leaves;
}

// Whether the composed record seals (ENCRYPTS) its file content — by recipient
// keys or by passphrase. `none` (public) and `hashesOnly` (fingerprint-only) do
// NOT encrypt. Sealing governs ONLY the file content: an additive Merkle batch
// is an independent top-level `merkle[]` peer that rides alongside any privacy
// mode, so it is never gated on this. `paramsForGroup` reads this to pick the
// seal branch.
export function isSealing(s: Pick<ComposeState, 'sealMode'>): boolean {
  return s.sealMode === 'people' || s.sealMode === 'passphrase';
}

type Batch = Pick<
  ComposeState,
  'merkleEnabled' | 'merkleLeavesText' | 'merkleFiles' | 'hashEachLine' | 'merkleUploadManifest'
>;

// How many leaves the batch of the record has: the files that were read, and the typed lines.
// It goes beside the files of the record however those are protected.
export function leafCount(
  s: Pick<Batch, 'merkleEnabled' | 'merkleLeavesText' | 'merkleFiles'>,
): number {
  if (!s.merkleEnabled) return 0;
  const read = s.merkleFiles.filter(({ status }) => status === 'done').length;
  return read + typedLeaves(s.merkleLeavesText).count;
}

// What is wrong with the leaves, if anything is.
export function leavesProblem(
  s: Pick<Batch, 'merkleEnabled' | 'merkleLeavesText' | 'merkleFiles' | 'hashEachLine'>,
): 'invalid-leaves' | 'too-many-leaves' | null {
  if (!s.merkleEnabled) return null;
  if (!s.hashEachLine && !typedLeaves(s.merkleLeavesText).areHashes) return 'invalid-leaves';
  return leafCount(s) > MAX_LEAVES ? 'too-many-leaves' : null;
}

// Whether the core has read every file that is a leaf of the batch.
export function areLeavesRead(s: Pick<ComposeState, 'merkleEnabled' | 'merkleFiles'>): boolean {
  return !s.merkleEnabled || s.merkleFiles.every(({ status }) => status === 'done');
}

// The Merkle batch as the core takes it, or null when there is none.
function merkleBatch(s: Batch): MerkleBatchDto | null {
  if (leafCount(s) === 0) return null;
  return {
    files: s.merkleFiles.flatMap(({ status, sha256Hex }) =>
      status === 'done' && sha256Hex !== null ? [sha256Hex] : [],
    ),
    text: s.merkleLeavesText,
    hash_each_line: s.hashEachLine,
    upload_manifest: s.merkleUploadManifest,
  };
}

// Whether a record is to be sealed to contacts who may have other addresses by now, or be gone:
// the address book was not read since.
function waitsForContacts(s: Pick<ComposeState, 'files' | 'sealMode' | 'recipients'>): boolean {
  return (
    s.files.length > 0 &&
    s.sealMode === 'people' &&
    s.recipients.some(({ ed25519Pub }) => ed25519Pub !== undefined) &&
    useContactsStore.getState().phase !== 'ready'
  );
}

// Every record of what is composed.
function everyRecord(
  record: (groupIndex: number) => ComposeParamsDto_Deserialize | null,
): ComposeParamsDto_Deserialize[] {
  const records: ComposeParamsDto_Deserialize[] = [];
  for (let next = record(0); next !== null; next = record(records.length)) records.push(next);
  return records;
}

// For how many whole seconds more the offer is good. It is counted from when it came, for the
// clock of the device can be another one than that of the gateway. One that was set back
// says nothing, and neither the core nor the user can go by the offer any more.
export function secondsLeft({
  offer,
  offeredAt,
}: Pick<ComposeState, 'offer' | 'offeredAt'>): number {
  const age = Math.ceil((Date.now() - offeredAt) / 1000);
  return offer === null || age < 0 ? 0 : Math.max(0, offer.lasts_secs - age);
}

// What the composed record contains and whether its files are settled. The
// single derivation both the publish gate and the view read. A Merkle batch is
// content whenever it is enabled and non-empty, in ANY privacy mode (it is an
// additive top-level peer, independent of sealing).
export function contentSummary(
  s: Pick<ComposeState, 'files' | 'merkleEnabled' | 'merkleLeavesText' | 'merkleFiles'>,
): { hasContent: boolean; anyFileHashing: boolean; anyFileError: boolean } {
  const hasFiles = s.files.length > 0;
  // An enabled batch counts as content as soon as it has a leaf SOURCE: a
  // typed line or an attached file, hashed or not, mirroring how an attached
  // content file is content while it hashes; the hashing/error flags below hold
  // the publish gate until it settles.
  const merkleActive = s.merkleEnabled;
  const hasMerkle =
    merkleActive && (s.merkleFiles.length > 0 || typedLeaves(s.merkleLeavesText).count > 0);
  const stillHashing = (f: AttachedFile): boolean => f.status === 'hashing';
  return {
    hasContent: hasFiles || hasMerkle,
    anyFileHashing:
      s.files.some(stillHashing) || (merkleActive && s.merkleFiles.some(stillHashing)),
    anyFileError: s.files.some(isNotRead) || (merkleActive && s.merkleFiles.some(isNotRead)),
  };
}

// ---------------------------------------------------------------------------
// Publish gating
// ---------------------------------------------------------------------------

// Why Publish is blocked, as a stable code the view has a text and maybe a button for.
export type BlockReasonCode =
  | 'needs-unlock'
  | 'needs-identity'
  | 'needs-provider'
  | 'needs-key'
  | 'needs-content'
  | 'needs-file-ok'
  | 'needs-hashing'
  | 'invalid-leaves'
  | 'too-many-leaves'
  | 'needs-file-to-seal'
  | 'needs-recipients-or-self'
  | 'needs-contacts'
  | 'needs-passphrase'
  | 'needs-public-ack'
  | 'invalid-supersedes'
  | 'needs-quote'
  | 'needs-funds'
  | 'too-large'
  | 'no-price';

export interface BlockReason {
  readonly code: BlockReasonCode;
  // Why there is no price for what is composed.
  readonly quoteError?: IpcErrorCode;
}

// The context a block-reason derivation needs beyond the composer state:
// session lock, the selections the view owns, and the account balance.
export interface BlockReasonContext {
  readonly locked: boolean;
  readonly identitySelected: boolean;
  // Whether there is a gateway, and the app has a key for it.
  readonly gateway: 'none' | 'without-key' | 'ready';
  // Passphrase entered and confirmed (the VALUE stays view-local; only its
  // readiness crosses into the gate).
  readonly passphraseReady: boolean;
  // The account balance in micro-USD, when known. Affordability compares it
  // against the price of all the records.
  readonly balanceMicros: string | null;
}

// Whether there is no price because the record does not fit into a transaction. The
// publish gate and the budget gauge both ask here, so they never disagree.
export function isQuoteTooLarge(
  quoteStatus: QuoteStatus,
  quoteError: IpcErrorCode | null,
): boolean {
  return quoteStatus === 'error' && quoteError === 'record-too-large';
}

// The FIRST failing publish gate, in the fixed priority order that is the
// publish contract, or null when the composer is publishable. It asks the address
// book whether it was read, so whoever shows the answer follows that as well.
export function deriveBlockReason(
  s: Pick<
    ComposeState,
    | 'files'
    | 'sealMode'
    | 'publicAck'
    | 'sealToSelf'
    | 'merkleEnabled'
    | 'merkleLeavesText'
    | 'merkleFiles'
    | 'hashEachLine'
    | 'recipients'
    | 'supersedesTx'
    | 'quoteStatus'
    | 'quoteError'
    | 'offer'
  >,
  ctx: BlockReasonContext,
): BlockReason | null {
  if (ctx.locked) return { code: 'needs-unlock' };
  if (!ctx.identitySelected) return { code: 'needs-identity' };
  if (ctx.gateway !== 'ready') {
    return { code: ctx.gateway === 'none' ? 'needs-provider' : 'needs-key' };
  }
  const content = contentSummary(s);
  if (!content.hasContent) return { code: 'needs-content' };
  if (content.anyFileError) return { code: 'needs-file-ok' };
  if (content.anyFileHashing) return { code: 'needs-hashing' };
  const leaves = leavesProblem(s);
  if (leaves !== null) return { code: leaves };
  // The privacy mode governs FILE content. With no files the record is a pure
  // Merkle batch (public by nature), so the mode is inert and the seal-specific
  // gates below never apply: the batch publishes in ANY mode. The one exception
  // is an explicit encryption intent that cannot be honored (recipients chosen in
  // people, or the passphrase mode) with nothing to encrypt. Block that (the
  // gateway also refuses a sealed-but-empty record) so the choice is never
  // silently dropped, but leave the inert DEFAULT (people, no recipients) alone
  // so a merkle-only record still prices and publishes there as a public batch.
  if (s.files.length === 0) {
    if ((s.sealMode === 'people' && s.recipients.length > 0) || s.sealMode === 'passphrase') {
      return { code: 'needs-file-to-seal' };
    }
  } else {
    const sealingPeople = s.sealMode === 'people';
    if (sealingPeople && s.recipients.length === 0 && !s.sealToSelf) {
      return { code: 'needs-recipients-or-self' };
    }
    if (waitsForContacts(s)) return { code: 'needs-contacts' };
    if (s.sealMode === 'passphrase' && !ctx.passphraseReady) {
      return { code: 'needs-passphrase' };
    }
    // Public mode requires the "public forever" acknowledgement, but only when
    // FILE content is going public; a merkle-only record has no file bytes to
    // warn about (its manifest visibility is the batch's own upload toggle).
    if (s.sealMode === 'public' && !s.publicAck) {
      return { code: 'needs-public-ack' };
    }
  }
  // A non-empty supersedes value must be a valid 64-hex transaction hash (the
  // same predicate the field-level warning and the record preview use). The
  // gateway quote does not validate it, so without this gate the user would
  // pass the quote, confirm the spend, and only then watch the publish fail.
  if (s.supersedesTx.trim().length > 0 && txHashIn(s.supersedesTx) === null) {
    return { code: 'invalid-supersedes' };
  }
  if (s.quoteStatus === 'error') {
    if (isQuoteTooLarge(s.quoteStatus, s.quoteError)) {
      return { code: 'too-large' };
    }
    return s.quoteError === null
      ? { code: 'no-price' }
      : { code: 'no-price', quoteError: s.quoteError };
  }
  if (s.quoteStatus !== 'ready' || s.offer === null) return { code: 'needs-quote' };
  if (ctx.balanceMicros !== null && isBelow(ctx.balanceMicros, s.offer.price_usd_micros)) {
    return { code: 'needs-funds' };
  }
  return null;
}

// The failures that pass by themselves: the price is asked for again after a while.
const PASSING: readonly IpcErrorCode[] = [
  'quote-unavailable',
  'provider-unreachable',
  'rate-limited',
];

// The canonical form of an optional per-scheme address (null passes through) —
// for the classical/pqc fields a contact or draft may leave unset.
function canonicalRecipientAddressOrNull(address: string | null): string | null {
  return address === null ? null : canonicalAddress(address);
}

// Whether the candidate is there already. Contacts are told apart by their signing keys: two
// of them can have an address in common, and are two recipients. An address that somebody
// pasted is nobody else than who has it.
export function isDuplicateRecipient(
  recipients: readonly RecipientEntry[],
  candidate: Pick<RecipientEntry, 'classical' | 'pqc' | 'ed25519Pub'>,
): boolean {
  const has = (one: string | null, other: string | null): boolean =>
    one !== null && canonicalRecipientAddressOrNull(one) === canonicalRecipientAddressOrNull(other);
  return recipients.some((one) =>
    one.ed25519Pub !== undefined && candidate.ed25519Pub !== undefined
      ? one.ed25519Pub === candidate.ed25519Pub
      : has(one.classical, candidate.classical) || has(one.pqc, candidate.pqc),
  );
}

const writeDraft = oneAtATime();

// How long after a change what is composed is kept: with everything that was changed since,
// for there can be many megabytes of it. Whoever goes on typing loses no more than that.
const KEEP_AFTER_MS = 1000;

// What the user has filled in, as a draft has it: not what would be published of it, but
// every recipient whichever addresses they have, and the Merkle batch as it was typed, also
// while it is left out. The passphrase is not here to be saved.
function draftFields(s: ComposeState): DraftFieldsDto_Deserialize {
  const { activeIdentityId } = useActiveIdentityStore.getState();
  const author: DraftAuthorDto | null =
    s.goneAuthor !== null
      ? { gone: s.goneAuthor }
      : activeIdentityId !== null
        ? { identity: activeIdentityId }
        : null;
  return {
    files: s.files.map(({ id }) => id),
    merkle: {
      is_on: s.merkleEnabled,
      text: s.merkleLeavesText,
      hash_each_line: s.hashEachLine,
      upload_manifest: s.merkleUploadManifest,
      files: s.merkleFiles.map(({ id }) => id),
    },
    mode: s.sealMode,
    seal_to_self: s.sealToSelf,
    recipients: s.recipients.map(({ classical, pqc, added, label, ed25519Pub }) => ({
      classical,
      post_quantum: pqc,
      added: [...added],
      label: label ?? null,
      signing_key: ed25519Pub ?? null,
    })),
    scheme_preference: s.schemePreference,
    sign: s.sign,
    author,
    supersedes_tx: s.supersedesTx.trim().length > 0 ? s.supersedesTx.trim() : null,
  };
}

export const useComposeStore = create<ComposeState>((set, get, store) => {
  // Rises with everything that changes what is composed here, and `openings` with every
  // draft that is about to take its place, or must not any more.
  let edits = 0;
  let openings = 0;
  // How many there were when what is composed was the same as a draft of it.
  let savedAt: number | null = null;

  const invalidateQuote = (): void => {
    set(({ priced }) => ({
      offer: null,
      quoteStatus: 'idle',
      quoteError: null,
      priced: priced + 1,
      pricedUnder: null,
    }));
  };

  // Change what is composed, and with it what is priced.
  const edit = (
    change: Partial<ComposeState> | ((now: ComposeState) => Partial<ComposeState>),
  ): void => {
    edits += 1;
    set(change);
    invalidateQuote();
    keepSoon();
  };

  // How many times the price was asked for.
  let requests = 0;

  const lists: Record<'files' | 'merkleFiles', AttachedList> = {
    files: { files: () => get().files, change: (files) => set({ files }) },
    merkleFiles: {
      files: () => get().merkleFiles,
      change: (merkleFiles) => set({ merkleFiles }),
      // A leaf is a part of what is priced, if it is still there. A file is priced by its
      // length, which the core looks up by itself.
      onRead: (readings) => {
        if (get().merkleFiles.some(({ reading }) => readings.has(reading))) invalidateQuote();
      },
    },
  };

  const attach = (list: 'files' | 'merkleFiles', chosen: readonly ChosenFileDto[]): void => {
    edits += 1;
    attachFiles(chosen, lists[list]);
    invalidateQuote();
    keepSoon();
  };

  // Show the files as they are now.
  const readAgain = (): void => {
    attach('files', get().files);
    attach('merkleFiles', get().merkleFiles);
  };

  // Whether nothing here can be changed: the core is publishing it.
  const isFrozen = (): boolean => get().publishInFlight;

  // Put another form in the place of this one. What the user would lose by that is set
  // aside: neither what is saved as a draft, nor what the core has by now.
  const replaceBy = (form: Partial<ComposeState>): void => {
    const now = get();
    const isLost = now.publicationId === null && savedAt !== edits && isFilledIn(now);
    edit({
      ...blankComposer(),
      ...form,
      forms: now.forms + 1,
      setAside: isLost ? composedForm(now) : null,
    });
  };

  // Show what a draft has in it, as `draftId`.
  const open = (
    draftId: string | null,
    { fields, files }: DraftContentDto_Serialize,
    publicationId: string | null,
  ): void => {
    const chosen = (ids: readonly number[]): ChosenFileDto[] =>
      ids.flatMap((file) => files.find((known) => known.id === file) ?? []);
    const { merkle: batch, author } = fields;
    replaceBy({
      draftId,
      merkleEnabled: batch.is_on,
      merkleLeavesText: batch.text,
      hashEachLine: batch.hash_each_line,
      merkleUploadManifest: batch.upload_manifest,
      sealMode: fields.mode,
      sealToSelf: fields.seal_to_self,
      schemePreference: fields.scheme_preference,
      recipients: recipientEntries(fields.recipients),
      sign: fields.sign,
      goneAuthor: author?.gone ?? null,
      supersedesTx: fields.supersedes_tx ?? '',
      publicationId,
    });
    // Whoever publishes here is who the user is everywhere else.
    if (author?.identity !== undefined) {
      useActiveIdentityStore.getState().setActiveIdentity(author.identity);
    }
    attach('files', chosen(fields.files));
    attach('merkleFiles', chosen(batch.files));
    followBook();
  };

  // The core keeps what is composed and saved nowhere else, for when the app is closed. Which
  // edit of it the core has, null when it has nothing, and undefined when that is not known.
  let kept: number | null | undefined = null;
  // Nothing takes the place of what is there from the last time before that is shown.
  let isShown = false;
  let isKeeping = false;
  let keeping: ReturnType<typeof setTimeout> | undefined;
  const unsaved = (): number | null => {
    const now = get();
    // What is being published the core has with the publication.
    const isKeptElsewhere = now.publicationId !== null || savedAt === edits;
    return isKeptElsewhere || !isFilledIn(now) ? null : edits;
  };
  // Whether there is something to tell the core, and it is the time for it. What is handed to
  // it to be published it takes out of there by itself.
  const isToBeKept = (): boolean => isShown && !isKeeping && !isFrozen() && unsaved() !== kept;
  const keep = async (): Promise<void> => {
    clearTimeout(keeping);
    keeping = undefined;
    if (!isToBeKept()) return;
    const now = unsaved();
    const composition =
      now === null ? null : { draft_id: get().draftId, fields: draftFields(get()) };
    isKeeping = true;
    const result = await settled(writeDraft(() => commands.compositionKeep(composition)));
    isKeeping = false;
    kept = isOk(result) ? now : undefined;
    if (isOk(result)) keepSoon();
    else keepLater();
  };
  const keepLater = (): void => {
    keeping ??= setTimeout(() => void keep(), KEEP_AFTER_MS);
  };
  const keepSoon = (): void => {
    if (!isToBeKept()) return;
    // What the user has put away is not to come back when the app is closed right now.
    if (unsaved() === null) void keep();
    else keepLater();
  };

  // It becomes a publication, and may become a form again.
  store.subscribe((now, before) => {
    const isAnother = now.publicationId !== before.publicationId;
    if (isAnother || now.publishInFlight !== before.publishInFlight) keepSoon();
  });

  // Show what was composed when the app was closed. What was begun meanwhile is set aside.
  const openKept = async (): Promise<void> => {
    if (isShown) return;
    const result = await settled(commands.compositionKept());
    if (isShown) return;
    isShown = true;
    if (isOk(result) && result.data !== null && !isFrozen()) {
      const { draft_id, content } = result.data;
      // It is another version of a draft that is being published, and not that draft.
      open(content.publication_id === null ? draft_id : null, content, null);
      kept = edits;
    }
    keepSoon();
  };

  // Have the recipients as the address book has them now. What is being published is as it
  // was confirmed.
  const followBook = (): void => {
    if (isFrozen() || get().publicationId !== null) return;
    const { contacts, phase } = useContactsStore.getState();
    const { recipients, readdressed } = get();
    const news: Readdressed[] = [];
    const now = recipients.flatMap((recipient) => {
      const { ed25519Pub } = recipient;
      const contact = contacts.find((one) => one.ed25519_pub === ed25519Pub);
      if (ed25519Pub === undefined) return [recipient];
      if (contact === undefined) {
        // Who is not known any more is somebody only once the book was read.
        if (phase !== 'ready') return [recipient];
        news.push({ ed25519Pub, label: recipient.label ?? '', isGone: true });
        return [];
      }
      const current = asInTheBook(recipient, contact);
      if (hasSameAddresses(current, recipient)) return [current];
      const isGone = current.classical === null && current.pqc === null;
      news.push({ ed25519Pub, label: contact.label, isGone });
      return isGone ? [] : [current];
    });
    if (news.length > 0) {
      const others = readdressed.filter(
        (one) => !news.some(({ ed25519Pub }) => ed25519Pub === one.ed25519Pub),
      );
      // An address that was pasted here stays, also if it is theirs for now.
      edit({ recipients: now, readdressed: [...others, ...news] });
    } else if (now.some((recipient, index) => recipient !== recipients[index])) {
      // Another name costs nothing.
      set({ recipients: now });
    }
  };
  useContactsStore.subscribe((now, before) => {
    if (now.contacts !== before.contacts || now.phase !== before.phase) followBook();
  });

  // The draft that is composed may have come to a publication with a backup. The same must not
  // be published a second time beside that. What the user has changed since is not that draft
  // any more.
  const followDraft = async (): Promise<void> => {
    const { draftId, publicationId } = get();
    if (draftId === null || publicationId !== null || isFrozen()) return;
    const draft = await settled(commands.draftLoad(draftId));
    const now = get();
    if (now.draftId !== draftId || now.publicationId !== null || isFrozen()) return;
    if (!isOk(draft) || draft.data === null || draft.data.publication_id === null) return;
    if (savedAt === edits) edit({ publicationId: draft.data.publication_id });
    else set({ draftId: null });
  };

  return {
    ...blankComposer(),
    setAside: null,
    forms: 0,
    priced: 0,
    offeredAt: 0,
    drafts: [],
    draftsPhase: 'loading',
    draftSaveInFlight: false,
    sentByPoeId: {},

    addFiles: (chosen) => {
      if (chosen.length > 0) attach('files', chosen);
    },
    removeFile: (id) => {
      edit((s) => ({ files: s.files.filter((f) => f.id !== id) }));
    },
    setMerkleEnabled: (on) => {
      edit({ merkleEnabled: on });
    },
    setMerkleLeavesText: (text) => {
      edit({ merkleLeavesText: text });
    },
    addMerkleFiles: (chosen) => {
      if (chosen.length === 0) {
        return;
      }
      // Attaching a file leaf turns hash-each-line OFF (and the section
      // disables the switch while any file leaf is present): the wire's single
      // `hash_each_line` flag covers EVERY leaf, so a hashed-text line cannot
      // ride alongside a verbatim file digest — with the flag on, the backend
      // would re-hash the digests as text and silently corrupt the commitment.
      // Typed lines must be 64-hex digests while files are attached.
      set({ hashEachLine: false });
      attach('merkleFiles', chosen);
    },
    removeMerkleFile: (id) => {
      edit((s) => ({ merkleFiles: s.merkleFiles.filter((f) => f.id !== id) }));
    },
    setHashEachLine: (on) => {
      edit({ hashEachLine: on });
    },
    setMerkleUploadManifest: (on) => {
      // The manifest choice changes the priced shape: a public manifest adds the
      // leaves-list upload bytes + the on-chain `uris` pointer, a private one adds
      // neither. Re-quote so the price tracks the choice.
      edit({ merkleUploadManifest: on });
    },
    saveMerkleManifest: async () => {
      // A leaf that is still to be read would be missing in what is saved.
      const batch = areLeavesRead(get()) ? merkleBatch(get()) : null;
      if (batch === null) {
        return null;
      }
      const result = await settled(commands.saveMerkleManifest(batch));
      return isOk(result) ? result.data : null;
    },
    setSealMode: (mode) => {
      // The recipients are kept for when the user comes back to them. That the files are
      // meant to be public is confirmed anew each time.
      edit({ sealMode: mode, publicAck: false });
    },
    setPublicAck: (on) => {
      // Pure UI gate: it changes no priced input, so it must NOT invalidate the
      // quote (a re-quote on every checkbox toggle would be wasteful and could
      // briefly ungate then re-gate publish).
      set({ publicAck: on });
    },
    setSealToSelf: (on) => {
      edit({ sealToSelf: on });
    },
    setSchemePreference: (kem) => {
      edit({ schemePreference: kem });
    },
    addRecipient: (address) => {
      const kem = classifyRecipient(address);
      if (kem === null) {
        return;
      }
      const canonical = canonicalAddress(address);
      const entry: RecipientEntry = {
        id: newLocalId('r'),
        classical: kem === 'x25519' ? canonical : null,
        pqc: kem === 'mlkem768x25519' ? canonical : null,
        added: [],
      };
      // Refuse a duplicate: the existing entry (raw or contact-backed) stays.
      if (isDuplicateRecipient(get().recipients, entry)) {
        return;
      }
      edit((s) => ({ recipients: [...s.recipients, entry] }));
    },
    addContactRecipient: (contact) => {
      if (!hasAddress(contact)) {
        return;
      }
      // One entry for one person, with every address they have.
      const entry: RecipientEntry = {
        id: newLocalId('r'),
        classical: canonicalRecipientAddressOrNull(contact.x25519_recipient),
        pqc: canonicalRecipientAddressOrNull(contact.xwing_recipient),
        added: [],
        label: contact.label,
        ed25519Pub: contact.ed25519_pub,
      };
      // Refuse a duplicate — e.g. this contact's address was already pasted
      // raw; the held entry stays (Save-to-contacts is the upgrade path).
      if (isDuplicateRecipient(get().recipients, entry)) {
        return;
      }
      edit((s) => ({
        recipients: [...s.recipients, entry],
        readdressed: s.readdressed.filter((one) => one.ed25519Pub !== contact.ed25519_pub),
      }));
    },
    removeRecipient: (id) => {
      edit((s) => {
        const removed = s.recipients.find((r) => r.id === id);
        return {
          recipients: s.recipients.filter((r) => r.id !== id),
          readdressed: s.readdressed.filter((one) => one.ed25519Pub !== removed?.ed25519Pub),
        };
      });
    },
    attachRecipientAddress: (id, address) => {
      const kem = classifyRecipient(address);
      if (kem === null) {
        return;
      }
      const canonical = canonicalAddress(address);
      // An address that somebody else here has is not the one of this recipient: they
      // could not read the record. What the recipient itself has is no such address.
      if (
        isDuplicateRecipient(
          get().recipients.filter((r) => r.id !== id),
          {
            classical: kem === 'x25519' ? canonical : null,
            pqc: kem === 'mlkem768x25519' ? canonical : null,
          },
        )
      ) {
        return;
      }
      edit((s) => ({
        recipients: s.recipients.map((r) =>
          r.id === id
            ? {
                ...r,
                classical: kem === 'x25519' ? canonical : r.classical,
                pqc: kem === 'mlkem768x25519' ? canonical : r.pqc,
                added: [...r.added.filter((one) => one !== kem), kem],
              }
            : r,
        ),
      }));
    },
    upgradeRecipientToContact: (id, contact) => {
      // Nothing can be sealed to them, so the address stays without a name.
      if (!hasAddress(contact)) return;
      // The contact is here already, or somebody pasted another address of theirs.
      if (
        isDuplicateRecipient(
          get().recipients.filter((r) => r.id !== id),
          {
            classical: contact.x25519_recipient,
            pqc: contact.xwing_recipient,
            ed25519Pub: contact.ed25519_pub,
          },
        )
      ) {
        return;
      }
      edit((s) => ({
        recipients: s.recipients.map((r) =>
          r.id === id
            ? {
                ...r,
                // Those of the contact and no others: the row bears their name.
                classical: canonicalRecipientAddressOrNull(contact.x25519_recipient),
                pqc: canonicalRecipientAddressOrNull(contact.xwing_recipient),
                added: [],
                label: contact.label,
                ed25519Pub: contact.ed25519_pub,
              }
            : r,
        ),
      }));
    },
    setSign: (sign) => {
      edit({ sign });
    },
    chooseAuthor: (id) => {
      edit({ goneAuthor: null });
      useActiveIdentityStore.getState().setActiveIdentity(id);
    },
    setSupersedesTx: (tx) => {
      // A superseding record signs by default: an unsigned supersede reads as
      // an unverified claim to verifiers, so the empty→non-empty transition of
      // the tx field nudges sign ON in the same update. One-shot per
      // transition — further typing is non-empty→non-empty and never
      // re-nudges, so an explicit sign-off afterwards sticks. Draft restore
      // goes through set state (not this setter) and keeps the saved choice.
      edit((s) => {
        const nudge = s.supersedesTx.trim().length === 0 && tx.trim().length > 0 && !s.sign;
        return nudge ? { supersedesTx: tx, sign: true } : { supersedesTx: tx };
      });
    },
    reset: () => {
      // Freely resettable once the publish is over: that is how "Compose another" starts a
      // fresh form.
      if (!isFrozen()) replaceBy({});
    },

    takeBack: (form) => {
      if (isFrozen()) return false;
      const { author, ...composed } = form;
      replaceBy(composed);
      if (author !== null) useActiveIdentityStore.getState().setActiveIdentity(author);
      // Those that were being read when the form was set aside were not read for it.
      readAgain();
      followBook();
      return true;
    },

    composeOf: (chosen) => {
      const { publicationId, published, reset, addFiles } = get();
      if (isFrozen() || (publicationId !== null && published.length === 0)) return false;
      if (publicationId !== null) reset();
      addFiles(chosen);
      return true;
    },

    prefillReply: (contact) => {
      // Refused as a whole while the form is out of reach, so that the caller can say so.
      if (isFrozen()) {
        return false;
      }
      get().reset();
      get().setSealMode('people');
      get().addContactRecipient(contact);
      get().setSchemePreference(contact.xwing_recipient !== null ? 'mlkem768x25519' : 'x25519');
      return true;
    },

    prefillSupersede: (tx) => {
      // `setSupersedesTx` nudges `sign: true` on the empty→non-empty transition its
      // one-shot handles, so signing-on-by-default is free — and a later explicit
      // sign-off still sticks (the nudge does not re-fire).
      if (isFrozen()) {
        return false;
      }
      get().reset();
      get().setSupersedesTx(tx);
      return true;
    },

    paramsForGroup: (groupIndex) => {
      const s = get();
      const sealing = isSealing(s);

      // Each file goes with the hash that is shown for it, so that the core can refuse a
      // price for anything else. One that is not read has none yet.
      const files = s.files.flatMap(({ id, sha256Hex, status }) =>
        status === 'done' && sha256Hex !== null ? [{ id, sha256_hex: sha256Hex }] : [],
      );
      if (files.length < s.files.length) return null;

      // An effective batch with an unsettled file leaf has no valid publish
      // shape: a pending file's digest is missing and an errored one never
      // arrives, so building params now would silently commit a partial
      // leaves-list. This holds in EVERY privacy mode: the batch is an additive
      // peer, so a sealed record carrying a Merkle batch is gated the same way.
      // The gate reports needs-hashing / needs-file-ok; this is the params-level
      // backstop for anything that bypasses the gate.
      if (!areLeavesRead(s) || leavesProblem(s) !== null) {
        return null;
      }

      if (waitsForContacts(s)) return null;

      const merkle = merkleBatch(s);

      const base: Omit<
        ComposeParamsDto_Deserialize,
        'recipients' | 'seal_to_self' | 'seal_to_recipients' | 'seal_passphrase'
      > = {
        files,
        merkle,
        // Hashes-only: the attached files publish their fingerprint only (no
        // upload, no encryption). It needs at least one file: a hashes-only record
        // with no files is just a Merkle batch, so the flag drops to false and the
        // record publishes as a plain merkle-only peer (the backend rejects a
        // hashes-only shape that carries no file). A sealed record ignores it.
        files_hash_only: s.sealMode === 'hashes-only' && s.files.length > 0,
        // The self-slot KEM preference. It governs ONLY a self-only seal (no
        // external recipients); the recipient-group branch below overrides it with
        // the group's resolved KEM, and every recipient-less shape (public,
        // hashes-only, passphrase, self-only) carries the store preference the
        // backend applies to a self slot.
        scheme_preference: s.schemePreference,
        sign: s.sign,
        supersedes_tx: txHashIn(s.supersedesTx),
      };

      // No file content: the record is a pure Merkle batch, which is public. The
      // privacy mode governs file content, so with nothing to encrypt it is inert
      // and the batch publishes as a public `merkle[]`-only record in EVERY mode,
      // the same params the public/hashes-only path builds (seal flags false,
      // files_hash_only false). An explicit encryption intent with nothing to
      // encrypt (recipients chosen in people, or the passphrase mode) has no valid
      // shape (the gate reports needs-file-to-seal, and the gateway refuses a
      // sealed-but-empty record), so return null there.
      if (s.files.length === 0) {
        if (
          merkle === null ||
          groupIndex !== 0 ||
          (s.sealMode === 'people' && s.recipients.length > 0) ||
          s.sealMode === 'passphrase'
        ) {
          return null;
        }
        return {
          ...base,
          seal_to_self: false,
          seal_to_recipients: false,
          seal_passphrase: false,
          recipients: [],
        };
      }

      // Not sealing: public/hashes-only, exactly one group, no recipients. The
      // seal flags emit false regardless of the (inert) self-copy flag.
      if (!sealing) {
        if (groupIndex !== 0) {
          return null;
        }
        return {
          ...base,
          seal_to_self: false,
          seal_to_recipients: false,
          seal_passphrase: false,
          recipients: [],
        };
      }

      // Passphrase sealing: exactly one group, no recipients, no self copy
      // (the self-copy flag is meaningful only in mode `people`). The
      // passphrase itself is NOT a parameter — it rides `publish_submit`'s
      // transient argument.
      if (s.sealMode === 'passphrase') {
        if (groupIndex !== 0) {
          return null;
        }
        return {
          ...base,
          seal_to_self: false,
          seal_to_recipients: false,
          seal_passphrase: true,
          recipients: [],
        };
      }

      // A record for the recipients of each encryption.
      if (s.recipients.length > 0) {
        const group = groupByKem(s.recipients, s.schemePreference)[groupIndex];
        if (!group) {
          return null;
        }
        return {
          ...base,
          seal_to_self: s.sealToSelf,
          seal_to_recipients: true,
          seal_passphrase: false,
          recipients: [...group.recipients],
          // With external recipients present the backend infers the record's KEM
          // from their address type; carry THIS group's resolved KEM so a self copy
          // rides the same scheme (the backend's self-slot preference is only
          // consulted when there are no external recipients).
          scheme_preference: group.kem,
        };
      }

      // Encrypting for people with no recipients: a self-copy-only record when
      // the self copy is on; otherwise there is nobody to seal to and no valid
      // publish shape exists (the gate reports needs-recipients-or-self).
      if (!s.sealToSelf || groupIndex !== 0) {
        return null;
      }
      return {
        ...base,
        seal_to_self: true,
        seal_to_recipients: false,
        seal_passphrase: false,
        recipients: [],
      };
    },

    invalidateQuote,

    requestQuote: async (identityId, account, circumstances) => {
      if (isFrozen()) return;
      const records = everyRecord(get().paramsForGroup);
      if (records.length === 0) return;
      const mine = (requests += 1);
      const { priced } = get();
      set({ offer: null, quoteStatus: 'loading', quoteError: null, pricedUnder: circumstances });
      const result = await settled(commands.quoteRequest(identityId, account, records));
      // Something else is composed by now, or the price was asked for again.
      if (get().priced !== priced || requests !== mine) return;
      if (isErr(result)) {
        const { code } = result.error;
        // It was read again as a leaf, and is not what is shown among the files.
        if (code === 'file-changed') {
          readAgain();
          return;
        }
        set({ quoteStatus: PASSING.includes(code) ? 'unavailable' : 'error', quoteError: code });
        return;
      }
      set({ offer: result.data, offeredAt: Date.now(), quoteStatus: 'ready' });
    },

    publish: async (offerId, passphrase) => {
      const { offer, draftId, draftSaveInFlight, sealMode } = get();
      // A save that ends after the publish would leave a draft of what was published.
      if (isFrozen() || draftSaveInFlight || offer?.id !== offerId) return;
      const schemes = everyRecord(get().paramsForGroup).map(({ recipients }) =>
        recipients[0] === undefined ? null : classifyRecipient(recipients[0]),
      );
      // The window gives the id, so that it can cancel from the first moment.
      const id = crypto.randomUUID();
      // A draft that is being opened would take the place of what is published.
      openings += 1;
      set({
        publishInFlight: true,
        publicationId: id,
        publishError: null,
        published: [],
      });
      // What is on its way there to be kept would come after what is published, and be there
      // when the app is opened again.
      await writeDraft(() => Promise.resolve());
      // The core has it with the publication instead, if it comes to that.
      kept = undefined;
      const result = await settled(
        commands.publishSubmit(id, offerId, draftId, sealMode === 'passphrase' ? passphrase : null),
      );
      if (isOk(result)) {
        set({
          publishInFlight: false,
          published: result.data.map((record, index) => ({ record, kem: schemes[index] ?? null })),
          draftId: null,
        });
        void get().refreshDrafts();
        return;
      }
      // What was paid for or may be published is kept by the core, to be continued there,
      // or the gateway has answered by now. Otherwise there is nothing but what is still
      // composed here.
      const publications = usePublicationsStore.getState();
      await publications.learnEnd(id);
      // Only when it is certain that nothing came of it can the same be published anew.
      const isOver = !isUnfinished(id) && usePublicationsStore.getState().ended[id] === null;
      set({
        publishInFlight: false,
        publicationId: isOver ? null : id,
        publishError: isOver ? result.error.code : null,
      });
      // The offer was taken up, or is not good any more.
      invalidateQuote();
      // What is composed on is the files as they are now, or without those that are gone.
      const { code } = result.error;
      if (isOver && (code === 'file-changed' || code === 'file-unavailable')) readAgain();
      if (isOver) followBook();
    },

    refreshDrafts: latest(commands.draftList, (result) =>
      set(isOk(result) ? { drafts: result.data, draftsPhase: 'ready' } : { draftsPhase: 'failed' }),
    ),

    saveDraft: async () => {
      // Refuse a re-entrant save before touching any state or IPC, mirroring
      // the publish() entry guard. Two concurrent saves would cross-clear the
      // single in-flight flag; a save mid-publish would race the publish's own
      // draft consumption.
      if (get().draftSaveInFlight || isFrozen()) return false;
      const s = get();
      const fields = draftFields(s);

      // The id is there before the core is asked: a save whose answer is lost is the
      // same draft when it is tried again.
      const draftId = s.draftId ?? crypto.randomUUID();
      const editsSaved = edits;
      set({ draftId, draftSaveInFlight: true });
      const result = await settled(writeDraft(() => commands.draftSave(draftId, fields)));
      set({ draftSaveInFlight: false });
      if (!isOk(result)) return false;
      savedAt = editsSaved;
      keepSoon();
      await get().refreshDrafts();
      return true;
    },

    deleteDraft: async (id) => {
      // In turn with the saves, so the last thing the user asked for is what is true. A
      // composer that holds this draft keeps what is in it, to be saved again or not.
      let deleted: DraftContentDto_Serialize | null = null;
      const result = await settled(
        writeDraft(async () => {
          const before = await commands.draftLoad(id);
          // Nobody could have it again.
          if (!isOk(before)) return before;
          deleted = before.data;
          return commands.draftDelete(id);
        }),
      );
      if (!isOk(result)) return null;
      if (get().draftId === id) savedAt = null;
      keepSoon();
      await get().refreshDrafts();
      return async () => {
        if (deleted === null) return false;
        const { fields, updated_at } = deleted;
        // It comes beside what was saved under its id since.
        const putBack = await settled(
          writeDraft(() => commands.draftPutBack(id, fields, updated_at)),
        );
        await get().refreshDrafts();
        return isOk(putBack);
      };
    },

    loadDraft: async (id) => {
      if (isFrozen()) return 'publishing';
      const mine = (openings += 1);
      const editsBefore = edits;
      // In turn with the saves and the deletions: it is opened as it was left last.
      const result = await settled(writeDraft(() => commands.draftLoad(id)));
      // The composer has something else by now: another draft, or what the user has begun
      // or is publishing.
      if (mine !== openings || editsBefore !== edits) return 'overtaken';
      if (!isOk(result)) return 'failed';
      if (result.data === null) {
        void get().refreshDrafts();
        return 'gone';
      }
      // What is in it may be being published already, and must not be a second time.
      open(id, result.data, result.data.publication_id);
      savedAt = edits;
      return 'opened';
    },

    follow: () =>
      listening(
        [
          events.archiveTaken.listen(() => {
            void get().refreshDrafts();
            void followDraft();
          }),
          events.sentLifecycleChanged.listen(({ payload: { poe_id, status, tx_hash } }) =>
            set((s) => ({
              sentByPoeId: { ...s.sentByPoeId, [poe_id]: { poe_id, status, tx_hash } },
            })),
          ),
        ],
        () => {
          void get().refreshDrafts();
          void openKept();
        },
      ),
  };
});

// The recipients of a draft. An address that is not one is left out, and so is who is there
// already. A contact may have got the address of somebody who was pasted, and both stay.
function recipientEntries(recipients: readonly DraftRecipient_Serialize[]): RecipientEntry[] {
  const entries: RecipientEntry[] = [];
  const of = (address: string | null, kem: Kem): string | null =>
    address !== null && classifyRecipient(address) === kem ? canonicalAddress(address) : null;
  for (const { classical, post_quantum, added, label, signing_key } of recipients) {
    const entry: RecipientEntry = {
      id: newLocalId('r'),
      classical: of(classical, 'x25519'),
      pqc: of(post_quantum, 'mlkem768x25519'),
      added,
      ...(label !== null ? { label } : {}),
      ...(signing_key !== null ? { ed25519Pub: signing_key } : {}),
    };
    if (entry.classical === null && entry.pqc === null) continue;
    const isContact = entry.ed25519Pub !== undefined;
    const alike = entries.filter(({ ed25519Pub }) => (ed25519Pub !== undefined) === isContact);
    if (!isDuplicateRecipient(alike, entry)) entries.push(entry);
  }
  return entries;
}
