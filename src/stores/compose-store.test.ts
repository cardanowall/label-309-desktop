// What the composer holds, and what that makes a publish of:
//   • paramsForGroup maps the sealing mode onto the wire flags (the mode table)
//     and yields a homogeneous (one-KEM) recipient set per record;
//   • the sealing mode is a single enum (recipients+passphrase cannot combine);
//   • deriveBlockReason reports the FIRST failing publish gate as a stable code;
//   • whatever changes what is priced voids the price.
// The price itself, the publish and the drafts have test files of their own.
//
// Assertions are on store state and the exact commands invoked — never on copy.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { ContactDto_Serialize, HashFileDto, IpcErrorCode } from '../bindings';
import { attach } from '../test-support/composing';
import { chosen, offerDto } from '../test-support/publishing';

const invokeMock = vi.fn();
type EventListener = (event: { payload: unknown }) => void;
const listeners = new Map<string, Set<EventListener>>();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, cb: EventListener) => {
    const set = listeners.get(name) ?? new Set<EventListener>();
    set.add(cb);
    listeners.set(name, set);
    return Promise.resolve(() => set.delete(cb));
  },
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

function emit(name: string, payload: unknown): void {
  for (const cb of listeners.get(name) ?? []) {
    cb({ payload });
  }
}

// Import AFTER the mocks are registered.
import {
  contentSummary,
  deriveBlockReason,
  isQuoteTooLarge,
  isSealing,
  leafCount,
  leavesProblem,
  MAX_LEAVES,
  useComposeStore,
  type BlockReasonContext,
} from './compose-store';
import { useContactsStore } from './contacts-store';

const IDENTITY = 'id-1';
const CLASSICAL = 'age1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqclassical';
const PQC = 'age1pqc1qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqpqc';

function hashFileDto(overrides: Partial<HashFileDto> = {}): HashFileDto {
  return {
    sha256_hex: 'a'.repeat(64),
    blake2b256_hex: 'b'.repeat(64),
    size: '1024',
    ...overrides,
  };
}

// Reset the store to a clean composer between tests. `reset()` no-ops while a
// publish promise is in flight (so a mid-publish navigation cannot wipe the
// composer), and the suite's own guard tests deliberately leave that flag set —
// so clear `publishInFlight` (and `draftSaveInFlight`) before resetting, or a
// leaked in-flight flag would stick the store across tests.
function resetStore(): void {
  useComposeStore.setState({
    publishInFlight: false,
    draftSaveInFlight: false,
  });
  useComposeStore.getState().reset();
  useComposeStore.setState({ drafts: [], sentByPoeId: {} });
}

// Route specific command names; the rest resolve to null. `hash_file` defaults to a
// successful digest so `addFiles` lands its file as `done`.
function routeCommands(handlers: Record<string, (args?: unknown) => unknown>): void {
  invokeMock.mockImplementation((cmd: string, args?: unknown) => {
    if (cmd === 'hash_file' && handlers[cmd] === undefined) {
      return Promise.resolve(hashFileDto());
    }
    const handler = handlers[cmd];
    return Promise.resolve(handler ? handler(args) : null);
  });
}

// Attach a public, priceable file (the baseline content a quote/publish needs).
// Sets the public mode explicitly so the emitted params carry no seal flags.
async function addContent(): Promise<void> {
  const s = useComposeStore.getState();
  s.setSealMode('public');
  await attach('content.bin');
}

beforeEach(() => {
  invokeMock.mockReset();
  listeners.clear();
  resetStore();
  // Default every command to null EXCEPT `hash_file`, which resolves to a benign
  // digest so a fire-and-forget `addFiles` hash always settles cleanly (a dangling
  // rejection would otherwise leak across test files). Individual tests override
  // this with their own `routeCommands` / `mockImplementation`.
  invokeMock.mockImplementation((cmd: string) =>
    cmd === 'hash_file' ? Promise.resolve(hashFileDto()) : Promise.resolve(null),
  );
});

afterEach(() => {
  vi.clearAllMocks();
});

describe('compose-store paramsForGroup', () => {
  // These tests assert the non-sealed (public) param mapping; the composer now
  // defaults to "encrypt for people", so establish the public baseline
  // explicitly. Sealing tests below override it with their own setSealMode.
  beforeEach(() => {
    useComposeStore.getState().setSealMode('public');
  });

  it('a sealed split yields a homogeneous one-KEM recipient set per group', async () => {
    const s = useComposeStore.getState();
    await attach('a.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);
    s.addRecipient(CLASSICAL);

    // Two groups: the X-Wing group (PQC) then the X25519 group (CLASSICAL).
    const g0 = useComposeStore.getState().paramsForGroup(0);
    const g1 = useComposeStore.getState().paramsForGroup(1);
    expect(g0?.recipients).toEqual([PQC]);
    expect(g0?.seal_to_recipients).toBe(true);
    expect(g1?.recipients).toEqual([CLASSICAL]);
    // Each split group carries its OWN resolved KEM as scheme_preference (the
    // X-Wing group post-quantum, the X25519 group classical), so a self copy in
    // either group would ride that group's matching scheme.
    expect(g0?.scheme_preference).toBe('mlkem768x25519');
    expect(g1?.scheme_preference).toBe('x25519');
    // The single file rides on the sealed record.
    expect(g0?.files.map(({ id }) => id)).toEqual([chosen('a.bin').id]);
    // A third group does not exist.
    expect(useComposeStore.getState().paramsForGroup(2)).toBeNull();
  });

  it('a non-sealed record carries no recipients and has exactly one group', async () => {
    await attach('p.bin');

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.recipients).toEqual([]);
    expect(g0?.seal_to_self).toBe(false);
    expect(g0?.seal_to_recipients).toBe(false);
    expect(g0?.files.map(({ id }) => id)).toEqual([chosen('p.bin').id]);
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });

  it('hashes-only publishes the fingerprint only — no upload, no sealing, Merkle still allowed', async () => {
    const s = useComposeStore.getState();
    await attach('h.bin');
    s.setSealMode('hashes-only');

    const state = useComposeStore.getState();
    // Hashes-only encrypts nothing, so it is not "sealing".
    expect(isSealing(state)).toBe(false);

    const g0 = state.paramsForGroup(0);
    expect(g0?.files_hash_only).toBe(true);
    expect(g0?.seal_to_self).toBe(false);
    expect(g0?.seal_to_recipients).toBe(false);
    expect(g0?.seal_passphrase).toBe(false);
    expect(g0?.recipients).toEqual([]);
    expect(g0?.files.map(({ id }) => id)).toEqual([chosen('h.bin').id]);
    // Exactly one record.
    expect(state.paramsForGroup(1)).toBeNull();

    // A Merkle batch is NOT suspended in hashes-only mode (no ciphertext), so its
    // leaves still publish alongside the fingerprint-only files.
    state.setMerkleEnabled(true);
    state.setMerkleLeavesText('aa'.repeat(32));
    expect(useComposeStore.getState().paramsForGroup(0)?.merkle?.text).toBe('aa'.repeat(32));
  });

  it('hashes-only with only a Merkle batch and no files publishes as a plain merkle-only record', () => {
    // With no files, hashes-only has nothing to fingerprint: the record is just
    // the Merkle batch. `files_hash_only` drops to false so the backend accepts it
    // as an unsealed merkle-only peer (a true `files_hash_only` with no files is
    // rejected as "hashes-only needs at least one file").
    const s = useComposeStore.getState();
    s.setSealMode('hashes-only');
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText('aa'.repeat(32));

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0).not.toBeNull();
    expect(g0?.files).toEqual([]);
    expect(g0?.files_hash_only).toBe(false);
    expect(g0?.merkle?.text).toBe('aa'.repeat(32));
  });

  it('a Merkle batch with no files lowers to PUBLIC params in every inert mode (people/public/hashes)', () => {
    // The reported bug: a default-people composer carrying only a Merkle batch
    // priced as "unknown" and could not publish, because paramsForGroup emitted a
    // seal_to_self shape with no files that the gateway rejects as sealed-but-
    // empty. With no files the privacy mode is inert, so the batch must lower to
    // PUBLIC params (all seal flags false, files_hash_only false), the exact
    // shape the public/hashes-only paths build, in EVERY mode, one record.
    const leaf = 'aa'.repeat(32);
    for (const mode of ['people', 'public', 'hashes-only'] as const) {
      useComposeStore.getState().reset();
      const s = useComposeStore.getState();
      s.setSealMode(mode);
      s.setMerkleEnabled(true);
      s.setMerkleLeavesText(leaf);

      const g0 = useComposeStore.getState().paramsForGroup(0);
      expect(g0, `mode=${mode}`).not.toBeNull();
      expect(g0?.seal_to_self).toBe(false);
      expect(g0?.seal_to_recipients).toBe(false);
      expect(g0?.seal_passphrase).toBe(false);
      expect(g0?.files_hash_only).toBe(false);
      expect(g0?.files).toEqual([]);
      expect(g0?.merkle?.text).toBe(leaf);
      expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
    }
  });

  it('a Merkle batch with no files has no publishable shape under an un-honorable seal intent', () => {
    // An explicit encryption intent with nothing to encrypt (recipients chosen in
    // people, or the passphrase mode) is NOT silently lowered to a public batch
    // (that would drop the choice); it has no group at any index, so publish/quote
    // never fire (the gate reports needs-file-to-seal).
    const leaf = 'aa'.repeat(32);

    useComposeStore.getState().reset();
    const withPassphrase = useComposeStore.getState();
    withPassphrase.setSealMode('passphrase');
    withPassphrase.setMerkleEnabled(true);
    withPassphrase.setMerkleLeavesText(leaf);
    expect(useComposeStore.getState().paramsForGroup(0)).toBeNull();

    useComposeStore.getState().reset();
    const withRecipient = useComposeStore.getState();
    withRecipient.setSealMode('people');
    withRecipient.setMerkleEnabled(true);
    withRecipient.setMerkleLeavesText(leaf);
    withRecipient.addRecipient(PQC);
    expect(useComposeStore.getState().paramsForGroup(0)).toBeNull();
  });

  it('encrypt-for-people with no recipients is a self-copy-only record — one group', async () => {
    const s = useComposeStore.getState();
    await attach('s.bin');
    // The self copy is default-ON, so entering the mode alone yields the
    // seal-to-self-only publish shape.
    s.setSealMode('people');

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_to_self).toBe(true);
    expect(g0?.seal_to_recipients).toBe(false);
    expect(g0?.recipients).toEqual([]);
    // A self-only seal (no external recipients) carries the store's scheme
    // preference verbatim (the backend picks the identity's key for THIS scheme).
    // Flipping the preference flips what the self copy seals under: the fix that
    // makes the "Classical" choice actually classical instead of silently X-Wing.
    expect(g0?.scheme_preference).toBe('mlkem768x25519');
    useComposeStore.getState().setSchemePreference('x25519');
    expect(useComposeStore.getState().paramsForGroup(0)?.scheme_preference).toBe('x25519');
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });

  it('encrypt-for-people with recipients maps the self-copy checkbox onto seal_to_self', async () => {
    const s = useComposeStore.getState();
    await attach('r.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);

    // Self copy ON (the default): the flag rides alongside the recipients.
    let g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_to_self).toBe(true);
    expect(g0?.seal_to_recipients).toBe(true);
    expect(g0?.recipients).toEqual([PQC]);

    // Self copy OFF: recipients only.
    useComposeStore.getState().setSealToSelf(false);
    g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_to_self).toBe(false);
    expect(g0?.seal_to_recipients).toBe(true);
    expect(g0?.recipients).toEqual([PQC]);
  });

  it('encrypt-for-people with nobody to seal to has no publishable shape', () => {
    const s = useComposeStore.getState();
    s.addFiles([chosen('n.bin')]);
    s.setSealMode('people');
    s.setSealToSelf(false);

    // No recipients, no self copy ⇒ no group exists at any index.
    expect(useComposeStore.getState().paramsForGroup(0)).toBeNull();
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });

  it('recipients whom no one scheme serves get a record each', async () => {
    const s = useComposeStore.getState();
    await attach('d.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);
    s.addRecipient(CLASSICAL);

    const g0 = useComposeStore.getState().paramsForGroup(0);
    const g1 = useComposeStore.getState().paramsForGroup(1);
    expect(g0?.recipients).toEqual([PQC]);
    expect(g1?.recipients).toEqual([CLASSICAL]);
  });

  it('the scheme preference decides the uniform record for dual-address recipients', async () => {
    const s = useComposeStore.getState();
    await attach('p.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);
    const id = useComposeStore.getState().recipients[0]!.id;
    useComposeStore.getState().attachRecipientAddress(id, CLASSICAL);

    // Post-quantum preference (the default) ⇒ the X-Wing address publishes.
    let g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.recipients).toEqual([PQC]);

    // Classical preference ⇒ the same correspondent's X25519 address.
    useComposeStore.getState().setSchemePreference('x25519');
    g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.recipients).toEqual([CLASSICAL]);
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });

  it('switching the sealing mode invalidates the quote and keeps the recipients', async () => {
    routeCommands({ quote_request: () => offerDto('offer-1') });
    const s = useComposeStore.getState();
    await attach('q.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);
    s.addRecipient(CLASSICAL);
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');

    useComposeStore.getState().setSealMode('passphrase');
    const state = useComposeStore.getState();
    // The price dropped with the mode change…
    expect(state.offer).toBeNull();
    expect(state.quoteStatus).toBe('idle');
    // …and the recipients are there for a switch back.
    expect(state.recipients).toHaveLength(2);
  });

  it('a public record carries N file items', async () => {
    await attach('1.bin', '2.bin', '3.bin');
    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.files.map(({ id }) => id)).toEqual([
      chosen('1.bin').id,
      chosen('2.bin').id,
      chosen('3.bin').id,
    ]);
  });

  it('a Merkle batch is additive — combinable with a file item', async () => {
    const s = useComposeStore.getState();
    await attach('f.bin');
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(`${'aa'.repeat(32)}\n${'bb'.repeat(32)}`);

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.files.map(({ id }) => id)).toEqual([chosen('f.bin').id]);
    expect(g0?.merkle).toEqual({
      files: [],
      text: `${'aa'.repeat(32)}\n${'bb'.repeat(32)}`,
      hash_each_line: false,
      upload_manifest: true,
    });
  });

  it('a Merkle batch rides alongside a sealed record: items[] and merkle[] are peers', async () => {
    // Orthogonality: `merkle[]` is an additive top-level peer, carried the same in
    // any privacy mode, so a sealed (encrypt-for-people) record with a file
    // publishes BOTH its sealed content AND the Merkle batch.
    const s = useComposeStore.getState();
    await attach('f.bin');
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText('aa'.repeat(32));
    s.setSealMode('people');

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_to_self).toBe(true);
    expect(g0?.merkle).toEqual({
      files: [],
      text: 'aa'.repeat(32),
      hash_each_line: false,
      upload_manifest: true,
    });
  });

  it('an enabled Merkle batch is content in any privacy mode, agreeing with the params', async () => {
    const s = useComposeStore.getState();
    await attach('f.bin');
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText('aa'.repeat(32));

    const batch = {
      files: [],
      text: 'aa'.repeat(32),
      hash_each_line: false,
      upload_manifest: true,
    };

    // Public: the batch is part of the record's content.
    expect(useComposeStore.getState().paramsForGroup(0)?.merkle).toEqual(batch);

    // Sealing: the SAME batch is still content and still rides the params.
    useComposeStore.getState().setSealMode('people');
    expect(useComposeStore.getState().paramsForGroup(0)?.merkle).toEqual(batch);
  });
});

describe('compose-store passphrase sealing', () => {
  it('the sealing mode is one enum — recipients and passphrase cannot combine', async () => {
    // The old model enforced mutual exclusion in setters; the mode enum makes
    // the combination unrepresentable. Switching modes never mixes flags in
    // the emitted params, whatever the (inert) self-copy flag says.
    const s = useComposeStore.getState();
    await attach('x.bin');
    s.setSealMode('people');
    s.addRecipient(PQC);
    expect(useComposeStore.getState().sealToSelf).toBe(true);

    useComposeStore.getState().setSealMode('passphrase');
    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_passphrase).toBe(true);
    // The self-copy flag and the recipient list stay in state (mode-scoped)
    // but never leak into a passphrase record's params.
    expect(g0?.seal_to_self).toBe(false);
    expect(g0?.seal_to_recipients).toBe(false);
    expect(g0?.recipients).toEqual([]);

    // Switching back to people restores the recipient shape wholesale.
    useComposeStore.getState().setSealMode('people');
    const g0People = useComposeStore.getState().paramsForGroup(0);
    expect(g0People?.seal_passphrase).toBe(false);
    expect(g0People?.seal_to_recipients).toBe(true);
    expect(g0People?.recipients).toEqual([PQC]);
  });

  it('passphrase sealing yields exactly one group with seal_passphrase and no recipients', async () => {
    const s = useComposeStore.getState();
    await attach('pw.bin');
    s.setSealMode('passphrase');

    const g0 = useComposeStore.getState().paramsForGroup(0);
    expect(g0?.seal_passphrase).toBe(true);
    expect(g0?.seal_to_self).toBe(false);
    expect(g0?.seal_to_recipients).toBe(false);
    expect(g0?.recipients).toEqual([]);
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });
});

describe('compose-store supersede sign-by-default', () => {
  it('entering a supersedes tx nudges sign on — only on the empty→non-empty transition', () => {
    const s = useComposeStore.getState();
    // Signing defaults on; turn it off so the supersede nudge re-enabling it is
    // observable.
    s.setSign(false);
    // Whitespace is not a transition: the field is still effectively empty.
    s.setSupersedesTx('   ');
    expect(useComposeStore.getState().sign).toBe(false);
    // The empty→non-empty transition flips sign on in the same update.
    useComposeStore.getState().setSupersedesTx('ab'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(true);
  });

  it('an explicit sign-off survives further edits of the supersedes tx (one-shot)', () => {
    useComposeStore.getState().setSupersedesTx('ab'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(true);
    // The user explicitly overrides the nudge…
    useComposeStore.getState().setSign(false);
    // …and keeps editing the tx: non-empty→non-empty never re-nudges.
    useComposeStore.getState().setSupersedesTx(`${'ab'.repeat(31)}cd`);
    useComposeStore.getState().setSupersedesTx('cd'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(false);
    // Clearing and re-entering is a NEW transition — the nudge fires again.
    useComposeStore.getState().setSupersedesTx('');
    useComposeStore.getState().setSupersedesTx('ef'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(true);
  });

  it('clearing the supersedes tx leaves sign untouched', () => {
    useComposeStore.getState().setSupersedesTx('ab'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(true);
    useComposeStore.getState().setSupersedesTx('');
    const state = useComposeStore.getState();
    expect(state.supersedesTx).toBe('');
    expect(state.sign).toBe(true);
  });
});

describe('compose-store lifecycle', () => {
  it('a sent-lifecycle-changed frame populates the Sent read-model forward-only', async () => {
    routeCommands({ draft_list: () => [] });
    const teardown = useComposeStore.getState().follow();

    emit('sent-lifecycle-changed', { poe_id: 'poe-x', status: 'submitting', tx_hash: null });
    emit('sent-lifecycle-changed', {
      poe_id: 'poe-x',
      status: 'confirmed',
      tx_hash: 'ab'.repeat(32),
    });

    const row = useComposeStore.getState().sentByPoeId['poe-x'];
    expect(row?.status).toBe('confirmed');
    expect(row?.tx_hash).toBe('ab'.repeat(32));

    teardown();
  });
});

describe('deriveBlockReason', () => {
  // A publishable baseline: content attached, everything unlocked and priced.
  // Individual cases break exactly one gate and assert the surfaced code.
  function baseState(): Parameters<typeof deriveBlockReason>[0] {
    return {
      files: [
        {
          ...chosen('ok.bin'),
          reading: 1,
          size: '10',
          status: 'done',
          sha256Hex: 'a'.repeat(64),
          blake2b256Hex: 'b'.repeat(64),
        },
      ],
      sealMode: 'public',
      // A public baseline is acknowledged, so it is publishable; the ack gate is
      // exercised by its own case below.
      publicAck: true,
      sealToSelf: true,
      merkleEnabled: false,
      merkleLeavesText: '',
      merkleFiles: [],
      hashEachLine: false,
      recipients: [],
      supersedesTx: '',
      quoteStatus: 'ready',
      quoteError: null,
      offer: offerDto('offer-1', ['200000']),
    };
  }
  function baseCtx(): BlockReasonContext {
    return {
      locked: false,
      identitySelected: true,
      gateway: 'ready',
      passphraseReady: true,
      balanceMicros: '1000000',
    };
  }

  it('returns null for a publishable composer', () => {
    expect(deriveBlockReason(baseState(), baseCtx())).toBeNull();
  });

  it('reports the first failing gate in the fixed priority order', () => {
    // Lock outranks everything…
    expect(
      deriveBlockReason(baseState(), { ...baseCtx(), locked: true, identitySelected: false })?.code,
    ).toBe('needs-unlock');
    // …then the identity, then the provider.
    expect(deriveBlockReason(baseState(), { ...baseCtx(), identitySelected: false })?.code).toBe(
      'needs-identity',
    );
    expect(deriveBlockReason(baseState(), { ...baseCtx(), gateway: 'none' })?.code).toBe(
      'needs-provider',
    );
    expect(deriveBlockReason(baseState(), { ...baseCtx(), gateway: 'without-key' })?.code).toBe(
      'needs-key',
    );
    // Content gates: nothing attached / a failed file / a file still hashing.
    expect(deriveBlockReason({ ...baseState(), files: [] }, baseCtx())?.code).toBe('needs-content');
    const file = baseState().files[0]!;
    expect(
      deriveBlockReason({ ...baseState(), files: [{ ...file, status: 'error' }] }, baseCtx())?.code,
    ).toBe('needs-file-ok');
    expect(
      deriveBlockReason({ ...baseState(), files: [{ ...file, status: 'hashing' }] }, baseCtx())
        ?.code,
    ).toBe('needs-hashing');
  });

  it('a Merkle batch with no files publishes in any inert mode; only an un-honorable seal blocks', () => {
    // A Merkle batch is a public peer, so with no files the record is a public
    // batch and the privacy mode is inert: it publishes in the default people
    // mode (no recipients), public, and hashes-only alike; the pricing/publish
    // gate must not suppress it. The block fires only for an explicit encryption
    // intent that has nothing to encrypt: recipients chosen (people), or the
    // passphrase mode.
    const merkleOnly = {
      ...baseState(),
      files: [],
      merkleEnabled: true,
      merkleLeavesText: 'aa'.repeat(32),
    };
    // Inert default (people, no recipients, self copy on): publishable public batch.
    expect(
      deriveBlockReason({ ...merkleOnly, sealMode: 'people', sealToSelf: true }, baseCtx()),
    ).toBeNull();
    // A merkle-only public record needs no "public forever" ack (there are no
    // file bytes to warn about; the manifest's visibility is the batch's toggle).
    expect(
      deriveBlockReason({ ...merkleOnly, sealMode: 'public', publicAck: false }, baseCtx()),
    ).toBeNull();
    expect(deriveBlockReason({ ...merkleOnly, sealMode: 'hashes-only' }, baseCtx())).toBeNull();
    // Explicit, un-honorable encryption intent: recipients chosen, or passphrase.
    expect(
      deriveBlockReason(
        {
          ...merkleOnly,
          sealMode: 'people',
          recipients: [{ id: 'r', classical: null, pqc: PQC, added: [] }],
        },
        baseCtx(),
      )?.code,
    ).toBe('needs-file-to-seal');
    expect(deriveBlockReason({ ...merkleOnly, sealMode: 'passphrase' }, baseCtx())?.code).toBe(
      'needs-file-to-seal',
    );
  });

  it('encrypt-for-people needs a recipient or the self copy; an unresolvable plan blocks', () => {
    // Nobody to seal to.
    expect(
      deriveBlockReason({ ...baseState(), sealMode: 'people', sealToSelf: false }, baseCtx())?.code,
    ).toBe('needs-recipients-or-self');
    // The self copy alone publishes.
    expect(
      deriveBlockReason({ ...baseState(), sealMode: 'people', sealToSelf: true }, baseCtx()),
    ).toBeNull();
    // Recipients whom no one scheme serves are no reason to wait.
    expect(
      deriveBlockReason(
        {
          ...baseState(),
          sealMode: 'people',
          recipients: [
            { id: 'a', classical: null, pqc: PQC, added: [] },
            { id: 'b', classical: CLASSICAL, pqc: null, added: [] },
          ],
        },
        baseCtx(),
      ),
    ).toBeNull();
  });

  it('the passphrase gate applies only in passphrase mode', () => {
    expect(
      deriveBlockReason(
        { ...baseState(), sealMode: 'passphrase' },
        {
          ...baseCtx(),
          passphraseReady: false,
        },
      )?.code,
    ).toBe('needs-passphrase');
    // Outside the mode an unready passphrase is irrelevant.
    expect(deriveBlockReason(baseState(), { ...baseCtx(), passphraseReady: false })).toBeNull();
  });

  it('the public-forever acknowledgement gate applies only to a public record with content', () => {
    // Public mode, box unchecked → blocked on the ack.
    expect(deriveBlockReason({ ...baseState(), publicAck: false }, baseCtx())?.code).toBe(
      'needs-public-ack',
    );
    // Checking it clears the gate.
    expect(deriveBlockReason({ ...baseState(), publicAck: true }, baseCtx())).toBeNull();
    // A sealing mode ignores the public ack entirely (people needs recipients,
    // not the public acknowledgement).
    expect(
      deriveBlockReason({ ...baseState(), sealMode: 'passphrase', publicAck: false }, baseCtx())
        ?.code,
    ).not.toBe('needs-public-ack');
    // Hashes-only is exempt (no file bytes go public), even with the box unchecked.
    expect(
      deriveBlockReason({ ...baseState(), sealMode: 'hashes-only', publicAck: false }, baseCtx()),
    ).toBeNull();
  });

  it('a malformed supersedes tx blocks publish before the spend confirmation', () => {
    // The gateway quote does not validate the supersedes reference, so without
    // this gate a non-64-hex value would sail through the quote, survive the
    // spend confirmation, and only fail at publish, wasting the ceremony.
    expect(deriveBlockReason({ ...baseState(), supersedesTx: 'abc123' }, baseCtx())?.code).toBe(
      'invalid-supersedes',
    );
    // A valid 64-hex hash publishes, as does the empty (and whitespace-only,
    // which paramsForGroup drops) field.
    expect(
      deriveBlockReason({ ...baseState(), supersedesTx: 'ab'.repeat(32) }, baseCtx()),
    ).toBeNull();
    expect(deriveBlockReason({ ...baseState(), supersedesTx: '   ' }, baseCtx())).toBeNull();
  });

  it('says why there is no price for what is composed', () => {
    const without = (quoteError: IpcErrorCode) =>
      deriveBlockReason(
        { ...baseState(), quoteStatus: 'error', quoteError, offer: null },
        baseCtx(),
      );
    expect(without('mixed-kem')).toEqual({ code: 'no-price', quoteError: 'mixed-kem' });
    // Only a record that does not fit sends the user to make it smaller, here and in the
    // gauge of its size.
    expect(without('record-too-large')).toEqual({ code: 'too-large' });
    expect(isQuoteTooLarge('error', 'record-too-large')).toBe(true);
    expect(isQuoteTooLarge('error', 'mixed-kem')).toBe(false);
  });

  it('waits for the price, then compares the balance against the SUMMED total', () => {
    expect(
      deriveBlockReason({ ...baseState(), quoteStatus: 'loading', offer: null }, baseCtx())?.code,
    ).toBe('needs-quote');

    // Two records of 200000 + 150000 micro-USD: a 300000 balance affords
    // either alone but not the set — needs-funds compares the sum.
    const offer = offerDto('offer-1', ['200000', '150000']);
    expect(
      deriveBlockReason(
        { ...baseState(), offer },
        {
          ...baseCtx(),
          balanceMicros: '300000',
        },
      )?.code,
    ).toBe('needs-funds');
    expect(
      deriveBlockReason(
        { ...baseState(), offer },
        {
          ...baseCtx(),
          balanceMicros: '350000',
        },
      ),
    ).toBeNull();
    // An unknown balance never blocks — the gateway is the overdraft authority.
    expect(
      deriveBlockReason(
        { ...baseState(), offer },
        {
          ...baseCtx(),
          balanceMicros: null,
        },
      ),
    ).toBeNull();
  });
});

describe('compose-store merkle files', () => {
  // The composer now defaults to "encrypt for people"; these Merkle-file tests
  // exercise the non-sealed baseline (Merkle is dropped from params under
  // sealing), so pin the public mode explicitly.
  beforeEach(() => {
    useComposeStore.getState().setSealMode('public');
  });

  const FILE_DIGEST = 'c'.repeat(64);
  const TEXT_LEAF = 'dd'.repeat(32);

  // Wait until every attached merkle file's fire-and-forget hash settles.
  async function merkleHashesSettled(): Promise<void> {
    await vi.waitFor(() => {
      expect(useComposeStore.getState().merkleFiles.every((f) => f.status !== 'hashing')).toBe(
        true,
      );
    });
  }

  it('an attached file hashes in the core and its sha2-256 digest becomes a leaf before the typed lines', async () => {
    routeCommands({ hash_file: () => hashFileDto({ sha256_hex: FILE_DIGEST }) });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(TEXT_LEAF);
    s.addMerkleFiles([chosen('leaf.bin')]);
    await merkleHashesSettled();

    const state = useComposeStore.getState();
    expect(state.merkleFiles).toHaveLength(1);
    expect(state.merkleFiles[0]?.status).toBe('done');
    expect(state.merkleFiles[0]?.sha256Hex).toBe(FILE_DIGEST);
    expect(invokeMock).toHaveBeenCalledWith('hash_file', {
      file: chosen('leaf.bin').id,
    });

    // The core has both, the files first; the flag is off (attaching a
    // file forced it off — one flag covers every leaf).
    const g0 = state.paramsForGroup(0);
    expect(g0?.merkle).toEqual({
      files: [FILE_DIGEST],
      text: TEXT_LEAF,
      hash_each_line: false,
      upload_manifest: true,
    });
  });

  it('attaching a file leaf turns hash-each-line off (one wire flag covers every leaf)', async () => {
    routeCommands({ hash_file: () => hashFileDto({ sha256_hex: FILE_DIGEST }) });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setHashEachLine(true);
    s.addMerkleFiles([chosen('leaf.bin')]);
    await merkleHashesSettled();

    expect(useComposeStore.getState().hashEachLine).toBe(false);
  });

  it('a merkle-files-only composer is publishable content once the hash settles', async () => {
    routeCommands({ hash_file: () => hashFileDto({ sha256_hex: FILE_DIGEST }) });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.addMerkleFiles([chosen('leaf.bin')]);
    await merkleHashesSettled();

    const state = useComposeStore.getState();
    expect(contentSummary(state)).toEqual({
      hasContent: true,
      anyFileHashing: false,
      anyFileError: false,
    });
    expect(state.paramsForGroup(0)?.merkle).toEqual({
      files: [FILE_DIGEST],
      text: '',
      hash_each_line: false,
      upload_manifest: true,
    });
  });

  it('a still-hashing file leaf is content that blocks the gate and the params (no partial leaves-list)', () => {
    // A hash_file that never resolves pins the file in `hashing`.
    routeCommands({ hash_file: () => new Promise(() => {}) });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.addMerkleFiles([chosen('slow.bin')]);

    const state = useComposeStore.getState();
    const summary = contentSummary(state);
    expect(summary.hasContent).toBe(true);
    expect(summary.anyFileHashing).toBe(true);
    expect(
      deriveBlockReason(
        { ...state, quoteStatus: 'ready', offer: offerDto('offer-1') },
        {
          locked: false,
          identitySelected: true,
          gateway: 'ready',
          passphraseReady: true,
          balanceMicros: null,
        },
      )?.code,
    ).toBe('needs-hashing');
    // The params-level backstop: an unsettled batch has no publish shape, so
    // nothing that bypasses the gate can commit a partial leaves-list.
    expect(state.paramsForGroup(0)).toBeNull();
  });

  it('an errored file leaf yields no leaf and blocks with needs-file-ok', async () => {
    routeCommands({
      hash_file: () => Promise.reject({ code: 'file-unavailable', message: 'gone' }),
    });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(TEXT_LEAF);
    s.addMerkleFiles([chosen('gone.bin')]);
    await merkleHashesSettled();

    const state = useComposeStore.getState();
    expect(state.merkleFiles[0]?.status).toBe('error');
    expect(
      deriveBlockReason(
        { ...state, quoteStatus: 'ready', offer: offerDto('offer-1') },
        {
          locked: false,
          identitySelected: true,
          gateway: 'ready',
          passphraseReady: true,
          balanceMicros: null,
        },
      )?.code,
    ).toBe('needs-file-ok');
    expect(state.paramsForGroup(0)).toBeNull();
  });

  it('removing a file leaf drops it from the leaves and invalidates the quote', async () => {
    routeCommands({
      hash_file: () => hashFileDto({ sha256_hex: FILE_DIGEST }),
      quote_request: () => offerDto('offer-1'),
    });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(TEXT_LEAF);
    s.addMerkleFiles([chosen('leaf.bin')]);
    await merkleHashesSettled();

    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');

    const id = useComposeStore.getState().merkleFiles[0]!.id;
    useComposeStore.getState().removeMerkleFile(id);

    const state = useComposeStore.getState();
    expect(state.merkleFiles).toEqual([]);
    expect(state.paramsForGroup(0)?.merkle).toMatchObject({ files: [], text: TEXT_LEAF });
    expect(state.quoteStatus).toBe('idle');
    expect(state.offer).toBeNull();
  });

  it('a landing file digest invalidates the quote — the leaf changes the priced record shape', async () => {
    // Hold the hash until after a quote is READY, then release it: the digest
    // arriving must drop the stale price (unlike a content file's display-only
    // digest, a leaf is part of the priced record).
    let release: (() => void) | undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    routeCommands({
      hash_file: (args) =>
        (args as { file: number }).file === chosen('leaf.bin').id
          ? gate.then(() => hashFileDto({ sha256_hex: FILE_DIGEST }))
          : hashFileDto(),
      quote_request: () => offerDto('offer-1'),
    });

    const s = useComposeStore.getState();
    await attach('content.bin');
    s.setMerkleEnabled(true);
    s.addMerkleFiles([chosen('leaf.bin')]);
    // Quote while the leaf is still hashing… (paramsForGroup refuses an
    // unsettled batch, so price the content file alone by disabling the batch
    // in between — then re-enable so the completion lands on an enabled batch.)
    useComposeStore.getState().setMerkleEnabled(false);
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');
    useComposeStore.getState().setMerkleEnabled(true);
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');

    release?.();
    await merkleHashesSettled();

    const state = useComposeStore.getState();
    expect(state.quoteStatus).toBe('idle');
    expect(state.offer).toBeNull();
  });

  it('a Merkle batch is not suspended while sealing: an unsettled leaf blocks the sealed publish too', async () => {
    // Orthogonality: the batch rides a sealed record, so an unsettled file leaf is
    // real content that holds the gate (needs-hashing) and refuses the params (no
    // partial leaves-list), in the sealing modes exactly as in public. The
    // content file hashes normally; the merkle leaf file never settles.
    routeCommands({
      hash_file: (args) =>
        (args as { file: number }).file === chosen('slow.bin').id
          ? new Promise(() => {})
          : hashFileDto(),
    });

    const s = useComposeStore.getState();
    s.addFiles([chosen('content.bin')]);
    s.setMerkleEnabled(true);
    s.addMerkleFiles([chosen('slow.bin')]);
    s.setSealMode('people');
    await vi.waitFor(() => {
      expect(useComposeStore.getState().files[0]?.status).toBe('done');
    });

    const state = useComposeStore.getState();
    // The batch counts as content and its unsettled leaf is still hashing…
    const summary = contentSummary(state);
    expect(summary.hasContent).toBe(true);
    expect(summary.anyFileHashing).toBe(true);
    // …so the sealed record's params refuse to build a partial leaves-list.
    expect(state.paramsForGroup(0)).toBeNull();
  });

  it('adding file leaves invalidates a ready quote', async () => {
    routeCommands({
      hash_file: () => hashFileDto({ sha256_hex: FILE_DIGEST }),
      quote_request: () => offerDto('offer-1'),
    });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(TEXT_LEAF);
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');

    useComposeStore.getState().addMerkleFiles([chosen('leaf.bin')]);
    expect(useComposeStore.getState().quoteStatus).toBe('idle');
    expect(useComposeStore.getState().offer).toBeNull();
    await merkleHashesSettled();
  });

  it('a private manifest rides the params and invalidates the quote', async () => {
    routeCommands({
      quote_request: () => offerDto('offer-1'),
    });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(TEXT_LEAF);
    // A fresh composer defaults to the public manifest.
    expect(useComposeStore.getState().merkleUploadManifest).toBe(true);

    // Opting out flips the params flag and re-prices (the manifest changes the
    // billed shape), never fabricating a price.
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');
    useComposeStore.getState().setMerkleUploadManifest(false);
    expect(useComposeStore.getState().quoteStatus).toBe('idle');
    expect(useComposeStore.getState().paramsForGroup(0)?.merkle).toEqual({
      files: [],
      text: TEXT_LEAF,
      hash_each_line: false,
      upload_manifest: false,
    });
  });

  it('saveMerkleManifest hands the batch to the core as it would be published and returns the saved-file summary', async () => {
    let sawBatch: unknown = null;
    routeCommands({
      save_merkle_manifest: (args) => {
        sawBatch = (args as { batch: unknown }).batch;
        return {
          written: true,
          path_basename: 'label309-merkle-manifest.cbor',
          bytes_written: '96',
        };
      },
    });

    const s = useComposeStore.getState();
    s.setMerkleEnabled(true);
    s.setMerkleLeavesText(`${'aa'.repeat(32)}\n${'bb'.repeat(32)}`);
    s.setMerkleUploadManifest(false);

    const saved = await useComposeStore.getState().saveMerkleManifest();
    expect(saved?.written).toBe(true);
    expect(saved?.path_basename).toBe('label309-merkle-manifest.cbor');
    expect(sawBatch).toEqual({
      files: [],
      text: `${'aa'.repeat(32)}\n${'bb'.repeat(32)}`,
      hash_each_line: false,
      upload_manifest: false,
    });
  });

  it('saveMerkleManifest is a no-op with nothing to save (no leaves)', async () => {
    routeCommands({
      save_merkle_manifest: () => {
        throw new Error('save_merkle_manifest must not be called with no leaves');
      },
    });
    // A fresh composer has an empty (disabled) batch, so there is nothing to save.
    const saved = await useComposeStore.getState().saveMerkleManifest();
    expect(saved).toBeNull();
    expect(invokeMock).not.toHaveBeenCalledWith('save_merkle_manifest', expect.anything());
  });
});

describe('the lines of a Merkle batch', () => {
  const DIGEST = 'dd'.repeat(32);
  const compose = (text: string, isText = false) => {
    const s = useComposeStore.getState();
    s.setSealMode('public');
    s.setMerkleEnabled(true);
    s.setHashEachLine(isText);
    s.setMerkleLeavesText(text);
    return useComposeStore.getState();
  };

  it('go to the core as they were typed, for a space can be a part of one', () => {
    const text = '  one \r\n\n two\t\n';
    const state = compose(text, true);
    expect(leafCount(state)).toBe(2);
    expect(state.paramsForGroup(0)?.merkle?.text).toBe(text);
  });

  it('are blank by what the core takes for white space', () => {
    // The sign for the order of the bytes is none, and the one for the next line is.
    expect(leafCount(compose('\uFEFF\n\uFEFF\n\u0085\n\u3000', true))).toBe(2);
    expect(leavesProblem(compose(`\u0085${DIGEST}`))).toBeNull();
    expect(leavesProblem(compose(`\uFEFF${DIGEST}`))).toBe('invalid-leaves');
  });

  it('have to be hashes unless they are to be hashed, before anything is priced', () => {
    expect(leavesProblem(compose(` ${DIGEST} \n${DIGEST.toUpperCase()}\n\n`))).toBeNull();
    const state = compose(`${DIGEST}\nnot a hash`);
    expect(leavesProblem(state)).toBe('invalid-leaves');
    expect(state.paramsForGroup(0)).toBeNull();
    expect(leavesProblem(compose(`${DIGEST}\nnot a hash`, true))).toBeNull();
  });

  it('are as many as a record holds, and not one more', () => {
    const full = 'x\n'.repeat(MAX_LEAVES);
    expect(leavesProblem(compose(full, true))).toBeNull();
    const state = compose(`${full}x`, true);
    expect(leavesProblem(state)).toBe('too-many-leaves');
    expect(state.paramsForGroup(0)).toBeNull();
    // What is left out is no obstacle.
    state.setMerkleEnabled(false);
    expect(leavesProblem(useComposeStore.getState())).toBeNull();
  });
});

describe('compose-store contact recipients', () => {
  const CONTACT_KEY = 'cc'.repeat(32);

  function contactDto(overrides: Partial<ContactDto_Serialize> = {}): ContactDto_Serialize {
    return {
      ed25519_pub: CONTACT_KEY,
      label: 'Alice',
      fingerprint: CONTACT_KEY,
      x25519_recipient: CLASSICAL,
      xwing_recipient: PQC,
      verified_via: null,
      verified_at: null,
      notes: null,
      added_at: '1700000000',
      ...overrides,
    };
  }

  beforeEach(() => useContactsStore.setState({ phase: 'ready' }));

  it('addContactRecipient adds ONE entry carrying both addresses + display metadata', () => {
    const s = useComposeStore.getState();
    s.setSealMode('people');
    s.addContactRecipient(contactDto());

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]).toMatchObject({
      classical: CLASSICAL,
      pqc: PQC,
      label: 'Alice',
      ed25519Pub: CONTACT_KEY,
    });
  });

  it('a contact with no receive address is a no-op', () => {
    useComposeStore
      .getState()
      .addContactRecipient(contactDto({ x25519_recipient: null, xwing_recipient: null }));
    expect(useComposeStore.getState().recipients).toHaveLength(0);
  });

  it('a contact with both addresses is in one record, by the address of the preferred encryption', async () => {
    const s = useComposeStore.getState();
    await attach('a.bin');
    s.setSealMode('people');
    s.addContactRecipient(contactDto());

    expect(useComposeStore.getState().paramsForGroup(0)).toMatchObject({
      recipients: [PQC],
      scheme_preference: 'mlkem768x25519',
    });
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();

    s.setSchemePreference('x25519');
    expect(useComposeStore.getState().paramsForGroup(0)).toMatchObject({
      recipients: [CLASSICAL],
      scheme_preference: 'x25519',
    });
    expect(useComposeStore.getState().paramsForGroup(1)).toBeNull();
  });

  it('a pasted address becomes the contact it was saved as, with the addresses of that only', () => {
    const s = useComposeStore.getState();
    s.addRecipient(CLASSICAL);
    const before = useComposeStore.getState().recipients[0]!;
    expect(before.label).toBeUndefined();

    // The user has put another address in the place of the pasted one before saving it.
    s.upgradeRecipientToContact(before.id, contactDto({ x25519_recipient: null }));
    const after = useComposeStore.getState().recipients[0]!;
    expect(after.id).toBe(before.id);
    expect(after).toMatchObject({
      classical: null,
      pqc: PQC,
      label: 'Alice',
      ed25519Pub: CONTACT_KEY,
    });
  });

  it('a pasted address stays what it is when the contact was saved without any', () => {
    const s = useComposeStore.getState();
    s.addRecipient(CLASSICAL);
    const before = useComposeStore.getState().recipients;
    const nobody = contactDto({ x25519_recipient: null, xwing_recipient: null });
    s.upgradeRecipientToContact(before[0]!.id, nobody);
    expect(useComposeStore.getState().recipients).toEqual(before);
  });

  it('addContactRecipient invalidates a held quote', async () => {
    routeCommands({ quote_request: () => offerDto('offer-1') });
    await addContent();
    await useComposeStore.getState().requestQuote(IDENTITY, 'account-1', 'now');
    expect(useComposeStore.getState().quoteStatus).toBe('ready');

    useComposeStore.getState().addContactRecipient(contactDto());
    expect(useComposeStore.getState().quoteStatus).toBe('idle');
    expect(useComposeStore.getState().offer).toBeNull();
  });

  // The store is the dedup authority: one correspondent/address can never
  // occupy two wrap slots of the same record, no matter which add path ran.
  it('refuses a raw paste of an address a picked contact already covers', () => {
    const s = useComposeStore.getState();
    s.addContactRecipient(contactDto());
    s.addRecipient(CLASSICAL);
    s.addRecipient(PQC);

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    // The contact-backed entry stayed intact.
    expect(recipients[0]).toMatchObject({ label: 'Alice', ed25519Pub: CONTACT_KEY });
  });

  it('refuses re-pasting a raw address that is already entered', () => {
    const s = useComposeStore.getState();
    s.addRecipient(CLASSICAL);
    s.addRecipient(CLASSICAL);
    expect(useComposeStore.getState().recipients).toHaveLength(1);
  });

  it('treats upper- and lower-case forms of one recipient as a single entry', () => {
    // Bech32 age recipients are case-insensitive: a case variant resolves to the
    // SAME backend public key, so storing both would seal two wrap slots for one
    // person. The store folds case before storing and comparing, so the second
    // (upper-case) paste is a duplicate, and the stored address is canonical
    // (lower-case) — exactly what the gateway parses.
    const s = useComposeStore.getState();
    s.setSealMode('people');
    s.addRecipient(CLASSICAL);
    s.addRecipient(CLASSICAL.toUpperCase());

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]?.classical).toBe(CLASSICAL);
  });

  it('refuses picking a contact whose address was already pasted raw — the raw entry stays', () => {
    const s = useComposeStore.getState();
    s.addRecipient(CLASSICAL);
    s.addContactRecipient(contactDto());

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    // The existing raw entry is untouched (Save-to-contacts is the upgrade
    // path, never a silent second entry).
    expect(recipients[0]?.label).toBeUndefined();
    expect(recipients[0]).toMatchObject({ classical: CLASSICAL, pqc: null });
  });

  it('refuses re-adding an upgraded entry via any of its addresses or the contact itself', () => {
    const s = useComposeStore.getState();
    s.addRecipient(CLASSICAL);
    const id = useComposeStore.getState().recipients[0]!.id;
    s.upgradeRecipientToContact(id, contactDto());

    s.addRecipient(PQC);
    s.addRecipient(CLASSICAL);
    s.addContactRecipient(contactDto());

    const recipients = useComposeStore.getState().recipients;
    expect(recipients).toHaveLength(1);
    expect(recipients[0]?.id).toBe(id);
  });

  it('attachRecipientAddress refuses an address another entry already holds', () => {
    // Attaching an address a DIFFERENT recipient already carries would seal it
    // into two wrap slots; the store refuses and leaves both entries as they were.
    const s = useComposeStore.getState();
    s.setSealMode('people');
    s.addRecipient(CLASSICAL); // entry A holds the classical address
    s.addRecipient(PQC); // entry B holds the post-quantum address
    const [entryA, entryB] = useComposeStore.getState().recipients;

    // Try to attach A's classical address onto B: rejected (A already holds it).
    useComposeStore.getState().attachRecipientAddress(entryB!.id, CLASSICAL);

    const after = useComposeStore.getState().recipients;
    expect(after).toHaveLength(2);
    // B did NOT gain the classical address; A is untouched.
    const b = after.find((r) => r.id === entryB!.id)!;
    const a = after.find((r) => r.id === entryA!.id)!;
    expect(b.classical).toBeNull();
    expect(b.pqc).toBe(PQC);
    expect(a.classical).toBe(CLASSICAL);
  });

  it('upgradeRecipientToContact refuses when another entry already holds that contact', () => {
    // Upgrading a raw entry to a contact whose signing key / address a DIFFERENT
    // entry already carries would duplicate the correspondent; the store refuses.
    const OTHER = `age1${'z'.repeat(52)}`;
    const s = useComposeStore.getState();
    s.setSealMode('people');
    s.addContactRecipient(contactDto()); // entry A: the full contact (CLASSICAL+PQC+key)
    s.addRecipient(OTHER); // entry B: an unrelated raw classical address
    const entryB = useComposeStore.getState().recipients.find((r) => r.classical === OTHER)!;

    // Upgrading B to the SAME contact A already holds is refused: no duplicate slot.
    s.upgradeRecipientToContact(entryB.id, contactDto());

    const after = useComposeStore.getState().recipients;
    expect(after).toHaveLength(2);
    // B stayed a raw entry — no label/key merged in, its address unchanged.
    const b = after.find((r) => r.id === entryB.id)!;
    expect(b.label).toBeUndefined();
    expect(b.ed25519Pub).toBeUndefined();
    expect(b.classical).toBe(OTHER);
  });

  it('prefillReply resets, seals to people, adds the contact, and prefers the hybrid scheme', () => {
    // Seed the composer with unrelated content so the reset is observable. Turn
    // signing OFF so the reset restoring the default (on) is observable too.
    const s = useComposeStore.getState();
    s.addRecipient(PQC);
    s.setSign(false);

    const applied = useComposeStore.getState().prefillReply(contactDto());
    expect(applied).toBe(true);

    const after = useComposeStore.getState();
    expect(after.sealMode).toBe('people');
    // The prior recipient is gone (reset ran); the reply carries ONE entry for
    // the contact, with both addresses + display metadata.
    expect(after.recipients).toHaveLength(1);
    expect(after.recipients[0]).toMatchObject({
      classical: CLASSICAL,
      pqc: PQC,
      label: 'Alice',
      ed25519Pub: CONTACT_KEY,
    });
    // A hybrid-capable contact prefers the post-quantum scheme; the reset also
    // restored the default sign flag (now on).
    expect(after.schemePreference).toBe('mlkem768x25519');
    expect(after.sign).toBe(true);
  });

  it('prefillReply prefers the classical scheme for a classical-only contact', () => {
    const applied = useComposeStore.getState().prefillReply(contactDto({ xwing_recipient: null }));
    expect(applied).toBe(true);
    expect(useComposeStore.getState().schemePreference).toBe('x25519');
  });

  it('prefillReply refuses and mutates NOTHING while a publish is in flight', () => {
    // A publish in flight owns the composer state. Seed a distinct composer, mark
    // the publish in flight, then attempt a reply: it must be refused wholesale —
    // sealMode, recipients, and scheme all survive unchanged (no scrambling).
    const s = useComposeStore.getState();
    s.setSealMode('passphrase');
    s.setSchemePreference('x25519');
    useComposeStore.setState({ publishInFlight: true });

    const applied = useComposeStore.getState().prefillReply(contactDto());
    expect(applied).toBe(false);

    const after = useComposeStore.getState();
    expect(after.sealMode).toBe('passphrase');
    expect(after.recipients).toHaveLength(0);
    expect(after.schemePreference).toBe('x25519');

    // Clear the flag so resetStore's reset() is not itself no-op'd for the next test.
    useComposeStore.setState({ publishInFlight: false });
  });
});

describe('compose-store prefillSupersede', () => {
  const TX = 'ab'.repeat(32);

  it('resets the form, sets the supersedes tx, and nudges signing on', () => {
    // Seed unrelated composer content so the reset is observable.
    const s = useComposeStore.getState();
    s.addRecipient('cd'.repeat(32));
    s.setSealMode('people');

    const applied = useComposeStore.getState().prefillSupersede(TX);
    expect(applied).toBe(true);

    const after = useComposeStore.getState();
    expect(after.supersedesTx).toBe(TX);
    // The empty→non-empty supersedes transition nudges signing on so the
    // replacement is verifiable.
    expect(after.sign).toBe(true);
    // The reset cleared the prior recipient + seal mode (back to the default,
    // which is now "encrypt for people").
    expect(after.recipients).toHaveLength(0);
    expect(after.sealMode).toBe('people');
  });

  it('refuses and mutates NOTHING while a publish is in flight', () => {
    const s = useComposeStore.getState();
    s.setSupersedesTx('ff'.repeat(32));
    s.setSign(false);
    useComposeStore.setState({ publishInFlight: true });

    const applied = useComposeStore.getState().prefillSupersede(TX);
    expect(applied).toBe(false);

    const after = useComposeStore.getState();
    // The in-flight composer is untouched: neither the tx nor the explicit
    // sign-off changed.
    expect(after.supersedesTx).toBe('ff'.repeat(32));
    expect(after.sign).toBe(false);

    // Clear the flag so resetStore's reset() is not itself no-op'd next test.
    useComposeStore.setState({ publishInFlight: false });
  });

  it('an explicit sign-off AFTER the prefill sticks (the one-shot nudge does not re-fire)', () => {
    const applied = useComposeStore.getState().prefillSupersede(TX);
    expect(applied).toBe(true);
    expect(useComposeStore.getState().sign).toBe(true);

    // The user overrides the nudge; editing the tx (non-empty→non-empty) must not
    // re-nudge, so the sign-off holds.
    useComposeStore.getState().setSign(false);
    useComposeStore.getState().setSupersedesTx('cd'.repeat(32));
    expect(useComposeStore.getState().sign).toBe(false);
  });
});
