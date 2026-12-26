// @vitest-environment jsdom

// Full composer journeys, driven end to end through the surface: build the
// record → quote → publish (behind the spend confirmation) → the success
// summary. Each journey asserts the wire-facing outcome — which commands ran
// and the exact submitted DTOs — plus the success state the user lands on.
// Assertions are on roles / disabled state / data hooks / command payloads,
// never on copy strings or CSS.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';
import type { ComposeParamsDto_Serialize, ContactDto_Serialize } from '../bindings';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));

import { useComposeStore } from '../stores/compose-store';
import { playClipboard } from '../test-support/clipboard';
import { publish, publishable, renderComposer, resetComposer } from '../test-support/composer';
import { answer, callsOf } from '../test-support/core';
import { chosen, publishedDto } from '../test-support/publishing';

function contactDto(
  overrides: Partial<ContactDto_Serialize> & Pick<ContactDto_Serialize, 'ed25519_pub'>,
): ContactDto_Serialize {
  return {
    label: 'Peer',
    fingerprint: overrides.ed25519_pub,
    x25519_recipient: null,
    xwing_recipient: null,
    verified_via: null,
    verified_at: null,
    notes: null,
    added_at: '1750000000',
    ...overrides,
  };
}

// Two dual-address contacts: a selection of both is UNIFORM under the default
// post-quantum preference (no resolution needed).
const ALICE = contactDto({
  ed25519_pub: 'a1'.repeat(32),
  label: 'Alice',
  x25519_recipient: 'age1alicepeerclassical',
  xwing_recipient: 'age1pqc1alicepeerhybrid',
});
const BOB = contactDto({
  ed25519_pub: 'b2'.repeat(32),
  label: 'Bob',
  x25519_recipient: 'age1bobpeerclassical',
  xwing_recipient: 'age1pqc1bobpeerhybrid',
});

// Raw pasted peers for the mixed journey: one post-quantum-only, one
// classical-only — an irreconcilable pair that split-publishes per scheme.
const PQC_PEER = 'age1pqc1mixedpeerhybrid';
const CLASSICAL_PEER = 'age1mixedpeerclassical';

const TX_HASH = 'cd'.repeat(32);

// The records the user confirmed: those of the last price that was asked for.
function confirmed(): ComposeParamsDto_Serialize[] {
  const asked = callsOf('quote_request') as Array<{ records: ComposeParamsDto_Serialize[] }>;
  return asked.at(-1)!.records;
}

// The passphrase that the core was given, or null. It is given one publish at a time.
function passphraseGiven(): string | null {
  const submits = callsOf('publish_submit') as Array<{ passphrase: string | null }>;
  expect(submits).toHaveLength(1);
  return submits[0]!.passphrase;
}

async function publishToTheEnd(): Promise<void> {
  await publish();
  await screen.findByTestId('compose-success');
  // The button that had the focus is gone: the outcome is what comes next.
  expect(document.activeElement).toBe(screen.getByTestId('compose-success-heading'));
}

let copied: string[];

beforeEach(() => {
  resetComposer();
  copied = playClipboard();
  answer({ publish_submit: () => [publishedDto('poe-1', { tx_hash: TX_HASH })] });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('composer journeys', () => {
  it('public: attach a file → quote → publish → success with the tx reference and full-hash copy', async () => {
    renderComposer();
    useComposeStore.getState().addFiles([chosen('pub.bin')]);

    // Public is the deliberate, last option now (the composer defaults to
    // "encrypt for people"), so switch to it explicitly, then check the "public
    // forever" acknowledgement the way a user would before the gate lifts.
    fireEvent.click(await screen.findByTestId('compose-privacy-public'));
    fireEvent.click(await screen.findByTestId('compose-public-ack'));

    await publishToTheEnd();

    // Exactly one public record was confirmed: the file, no sealing.
    expect(confirmed()).toEqual([
      expect.objectContaining({
        files: [{ id: chosen('pub.bin').id, sha256_hex: 'a'.repeat(64) }],
        seal_to_self: false,
        seal_to_recipients: false,
        seal_passphrase: false,
        recipients: [],
      }),
    ]);
    expect(passphraseGiven()).toBeNull();

    // The success row carries the TX badge (truncated on screen)…
    expect(screen.getByTestId('compose-success-tx')).not.toBeNull();
    expect(screen.getByTestId(`tx-ref-${TX_HASH}`)).not.toBeNull();
    // …and its copy button puts the FULL 64-hex hash on the clipboard.
    fireEvent.click(screen.getByTestId('compose-success-tx-copy'));
    await waitFor(() => {
      expect(screen.getByTestId('compose-success-tx-copy').getAttribute('data-copied')).toBe(
        'true',
      );
    });
    expect(copied).toEqual([TX_HASH]);
  });

  it('sealed to people via contact picks: one uniform record carrying every group address', async () => {
    answer({ list_contacts: () => [ALICE, BOB] });
    renderComposer();
    useComposeStore.getState().addFiles([chosen('sealed.bin')]);

    fireEvent.click(await screen.findByTestId('compose-privacy-people'));
    const input = await screen.findByTestId('compose-recipient-input');
    fireEvent.focus(input);
    fireEvent.click(await screen.findByTestId(`compose-recipient-option-${ALICE.ed25519_pub}`));
    fireEvent.focus(input);
    fireEvent.click(await screen.findByTestId(`compose-recipient-option-${BOB.ed25519_pub}`));
    expect(screen.getAllByTestId('compose-recipient-row')).toHaveLength(2);
    // Both have an address of the preferred encryption.
    expect(screen.queryByTestId('compose-missing-addresses')).toBeNull();

    await publishToTheEnd();

    // ONE record, sealed to both recipients' post-quantum addresses plus the
    // default self copy.
    expect(confirmed()).toEqual([
      expect.objectContaining({
        recipients: [ALICE.xwing_recipient, BOB.xwing_recipient],
        seal_to_recipients: true,
        seal_to_self: true,
        seal_passphrase: false,
      }),
    ]);
    expect(passphraseGiven()).toBeNull();

    // The single success row is labelled with the record's scheme.
    const rows = screen.getAllByTestId('compose-success-row');
    expect(rows).toHaveLength(1);
    expect(rows[0]!.querySelector('[data-scheme]')?.getAttribute('data-scheme')).toBe(
      'mlkem768x25519',
    );
  });

  it('passphrase: only the publish itself is given it, and nothing keeps it', async () => {
    renderComposer();
    useComposeStore.getState().addFiles([chosen('pw.bin')]);

    fireEvent.click(await screen.findByTestId('compose-privacy-passphrase'));
    fireEvent.change(await screen.findByTestId('compose-passphrase'), {
      target: { value: 'journey pass 309' },
    });
    fireEvent.change(screen.getByTestId('compose-passphrase-confirm'), {
      target: { value: 'journey pass 309' },
    });

    await publishToTheEnd();

    expect(confirmed()).toEqual([
      expect.objectContaining({
        seal_passphrase: true,
        seal_to_self: false,
        seal_to_recipients: false,
        recipients: [],
      }),
    ]);
    expect(passphraseGiven()).toBe('journey pass 309');
    const elsewhere = [callsOf('quote_request'), useComposeStore.getState()];
    expect(JSON.stringify(elsewhere)).not.toContain('journey pass 309');
  });

  it('mixed schemes: the split default prices and publishes two records, told apart in success', async () => {
    answer({ publish_submit: () => [publishedDto('poe-1'), publishedDto('poe-2')] });
    renderComposer();
    useComposeStore.getState().addFiles([chosen('mix.bin')]);

    fireEvent.click(await screen.findByTestId('compose-privacy-people'));
    const input = await screen.findByTestId('compose-recipient-input');
    fireEvent.change(input, { target: { value: PQC_PEER } });
    fireEvent.keyDown(input, { key: 'Enter' });
    fireEvent.change(input, { target: { value: CLASSICAL_PEER } });
    fireEvent.keyDown(input, { key: 'Enter' });

    // The form says what that means.
    await screen.findByTestId('compose-missing-addresses');

    // The question names every record of the split with its price, one row per scheme.
    fireEvent.click(await publishable());
    const question = await screen.findByTestId('compose-confirm-dialog');
    expect(question.getAttribute('data-records')).toBe('2');
    expect(screen.queryByTestId('compose-quote-record-mlkem768x25519')).not.toBeNull();
    expect(screen.queryByTestId('compose-quote-record-x25519')).not.toBeNull();
    fireEvent.click(screen.getByTestId('compose-confirm-publish'));
    await screen.findByTestId('compose-success');

    // Two records in the one publish, each for the recipients of one scheme.
    expect(confirmed().map(({ recipients }) => recipients)).toEqual([[PQC_PEER], [CLASSICAL_PEER]]);
    expect(passphraseGiven()).toBeNull();

    // The success summary shows both records, told apart by scheme chip.
    const rows = screen.getAllByTestId('compose-success-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]!.querySelector('[data-scheme]')?.getAttribute('data-scheme')).toBe(
      'mlkem768x25519',
    );
    expect(rows[1]!.querySelector('[data-scheme]')?.getAttribute('data-scheme')).toBe('x25519');
  });
});
