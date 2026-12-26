// @vitest-environment jsdom

// The record schematic is a pure function of the preview model. These tests pin
// that it mirrors the composed record faithfully: the readable field grouping
// (v, items, merkle, supersedes, sigs; a comprehension aid, not the canonical
// CBOR byte order), the per-item shape (hashes, plus uris once uploaded, plus
// enc when sealed), the encryption detail (recipient KEM + slot count, or the
// passphrase stanza), and that a superseding record actually shows its
// supersedes link (the field that used to be dropped from the sketch entirely).
// Assertions are on the rendered structure, never CSS.

import { cleanup, render as rtlRender, screen } from '@testing-library/react';
import { type ReactElement } from 'react';
import { afterEach, describe, expect, it } from 'vitest';

import { RecordSchematic, type RecordPreviewModel } from './record-schematic';

function model(overrides: Partial<RecordPreviewModel> = {}): RecordPreviewModel {
  return {
    itemCount: 0,
    itemsUploaded: false,
    sealed: false,
    kemMode: null,
    recipientSlots: 0,
    hasMerkle: false,
    merkleManifestUploaded: false,
    merkleLeafCount: 0,
    supersedesTx: null,
    signedIdentity: false,
    ...overrides,
  };
}

function renderSchematic(m: RecordPreviewModel): string {
  rtlRender((<RecordSchematic model={m} />) as unknown as ReactElement);
  return screen.getByTestId('compose-preview-schematic').textContent ?? '';
}

afterEach(() => cleanup());

describe('RecordSchematic', () => {
  it('renders the full sealed-to-people record with every field in canonical order', () => {
    const text = renderSchematic(
      model({
        itemCount: 5,
        itemsUploaded: true,
        sealed: true,
        kemMode: 'mlkem768x25519',
        recipientSlots: 2,
        hasMerkle: true,
        merkleLeafCount: 5,
        supersedesTx: 'ab'.repeat(32),
        signedIdentity: true,
      }),
    );

    // Every top-level field is present…
    for (const fragment of ['"v"', '"items"', '"merkle"', '"supersedes"', '"sigs"']) {
      expect(text).toContain(fragment);
    }
    // …in the readable field grouping (content, link, signature).
    expect(text.indexOf('"items"')).toBeLessThan(text.indexOf('"merkle"'));
    expect(text.indexOf('"merkle"')).toBeLessThan(text.indexOf('"supersedes"'));
    expect(text.indexOf('"supersedes"')).toBeLessThan(text.indexOf('"sigs"'));

    // A sealed, uploaded item carries hashes + uris + enc.
    expect(text).toContain('{ hashes, uris, enc },…]');
    // The encryption detail: the recipient KEM and the total slot count.
    expect(text).toContain('enc.kem: "mlkem768x25519"');
    expect(text).toContain('enc.slots: 2');
    // The Merkle leaf count and the (truncated) supersedes link both show.
    expect(text).toContain('leaf_count: 5');
    expect(text).toContain('…');
    expect(text).toContain('ababababab');
  });

  it('shows a hashes-only item without uris or enc', () => {
    const text = renderSchematic(model({ itemCount: 3, itemsUploaded: false, sealed: false }));
    expect(text).toContain('{ hashes },…]');
    expect(text).not.toContain('uris');
    expect(text).not.toContain('enc');
  });

  it('marks passphrase sealing as an enc mode, with no recipient KEM', () => {
    const text = renderSchematic(
      model({ itemCount: 1, itemsUploaded: true, sealed: true, kemMode: null }),
    );
    expect(text).toContain('{ hashes, uris, enc },…]');
    expect(text).toContain('enc.mode: passphrase');
    expect(text).not.toContain('enc.kem');
    expect(text).not.toContain('enc.slots');
  });

  it('renders a merkle-only record with no items line', () => {
    const text = renderSchematic(model({ hasMerkle: true, merkleLeafCount: 4 }));
    expect(text).not.toContain('"items"');
    expect(text).toContain('"merkle"');
    expect(text).toContain('leaf_count: 4');
  });

  it('shows the merkle uris pointer only when the manifest is uploaded', () => {
    // An uploaded manifest puts an ar:// leaves-list pointer on the commit; a
    // private (root-only) manifest carries none. The sketch mirrors the choice.
    const uploaded = renderSchematic(
      model({ hasMerkle: true, merkleLeafCount: 4, merkleManifestUploaded: true }),
    );
    expect(uploaded).toContain('leaf_count: 4, uris }]');
    cleanup();
    const priv = renderSchematic(
      model({ hasMerkle: true, merkleLeafCount: 4, merkleManifestUploaded: false }),
    );
    expect(priv).toContain('leaf_count: 4 }]');
    expect(priv).not.toContain('uris');
  });

  it('omits supersedes and sigs when the record has neither', () => {
    const text = renderSchematic(model({ itemCount: 1, itemsUploaded: true }));
    expect(text).not.toContain('supersedes');
    expect(text).not.toContain('sigs');
    // The last present entry carries no trailing comma before the closing brace.
    expect(text.replace(/\s/g, '')).not.toContain(',}');
  });
});
