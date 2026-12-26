// A schematic of the Label 309 record currently being composed. The numbers are
// real (derived from live compose state) but the structure is a sketch: the
// `/* N */` markers and the absence of concrete item hashes make clear this is
// the record SHAPE, not the final canonical CBOR (a sealed item mints its
// ciphertext URI only at publish). The top-level fields are grouped for reading
// (content, then the supersedes link, then the signature), NOT the canonical
// CBOR byte order (which is length-first, so `sigs` actually sorts near the
// front); this is a comprehension aid, not the wire layout.

import { type ReactElement, type ReactNode } from 'react';

export interface RecordPreviewModel {
  // Number of record items[] (attached files; in hashes-only mode their
  // fingerprints publish without upload).
  readonly itemCount: number;
  // Whether each item carries a `uris[]` pointer: true once its bytes are
  // uploaded (public or sealed content), false for hashes-only (never uploaded).
  readonly itemsUploaded: boolean;
  // Effective seal state: the record carries per-item `enc` (people or
  // passphrase sealing; already collapsed for hash-only / public).
  readonly sealed: boolean;
  // The recipient KEM when sealing to people, or null (public, hash-only, or
  // passphrase sealing, which has no recipient KEM line; its envelope is a
  // passphrase stanza instead).
  readonly kemMode: 'mlkem768x25519' | 'x25519' | null;
  // Encryption slots sealed to: self + external recipients. Zero when not
  // sealing to people.
  readonly recipientSlots: number;
  readonly hasMerkle: boolean;
  // Whether the merkle commit carries a `uris[]` pointer to its uploaded
  // leaves-list manifest (the default); false for a root-only private manifest.
  readonly merkleManifestUploaded: boolean;
  readonly merkleLeafCount: number;
  // The tx hash this record supersedes (full hex), or null when it replaces
  // nothing. Rendered truncated.
  readonly supersedesTx: string | null;
  readonly signedIdentity: boolean;
}

function Key({ children }: { readonly children: string }): ReactElement {
  return <span className="text-primary">{children}</span>;
}
function Str({ children }: { readonly children: string }): ReactElement {
  return <span className="text-success-text">{children}</span>;
}
function Num({ children }: { readonly children: string }): ReactElement {
  return <span className="text-warning-text">{children}</span>;
}
function Dim({ children }: { readonly children: ReactNode }): ReactElement {
  return <span className="text-muted-foreground">{children}</span>;
}

// A short, recognisable form of a 64-hex tx hash for the sketch (a tx hash is
// public, so showing head+tail leaks nothing). A short/odd input is shown as-is.
function truncateHash(hash: string): string {
  const h = hash.trim();
  return h.length > 18 ? `${h.slice(0, 10)}…${h.slice(-4)}` : h;
}

// One top-level record entry: its `"key": value` render plus optional indented
// annotation lines (e.g. the per-item `enc` detail under `items`).
interface Entry {
  readonly key: string;
  readonly main: ReactNode;
  readonly detail?: readonly ReactNode[];
}

export function RecordSchematic({ model }: { readonly model: RecordPreviewModel }): ReactElement {
  const entries: Entry[] = [];

  entries.push({
    key: 'v',
    main: (
      <>
        <Key>&quot;v&quot;</Key>: <Num>1</Num>
      </>
    ),
  });

  if (model.itemCount > 0) {
    // Each item is `{ hashes[, uris][, enc] }`: hashes always, uris once the
    // bytes are uploaded, enc when sealed.
    const parts = ['hashes'];
    if (model.itemsUploaded) parts.push('uris');
    if (model.sealed) parts.push('enc');

    const detail: ReactNode[] = [];
    if (model.sealed && model.kemMode !== null) {
      detail.push(
        <>
          <Dim>enc.kem: </Dim>
          <Str>{model.kemMode === 'mlkem768x25519' ? '"mlkem768x25519"' : '"x25519"'}</Str>
        </>,
      );
      detail.push(
        <>
          <Dim>enc.slots: </Dim>
          <Num>{String(model.recipientSlots)}</Num>
        </>,
      );
    } else if (model.sealed) {
      // Passphrase sealing: one Argon2id stanza, no recipient KEM.
      detail.push(<Dim>enc.mode: passphrase</Dim>);
    }

    entries.push({
      key: 'items',
      main: (
        <>
          <Key>&quot;items&quot;</Key>: <Dim>{`/* ${model.itemCount} */`}</Dim>
          {` [{ ${parts.join(', ')} },…]`}
        </>
      ),
      detail: detail.length > 0 ? detail : undefined,
    });
  }

  if (model.hasMerkle) {
    // The commit carries a `uris` pointer to its uploaded leaves-list manifest
    // (the default); a private manifest is root-only.
    entries.push({
      key: 'merkle',
      main: (
        <>
          <Key>&quot;merkle&quot;</Key>: [{'{ root, '}
          <Dim>leaf_count: </Dim>
          <Num>{String(model.merkleLeafCount)}</Num>
          {model.merkleManifestUploaded ? ', uris }]' : ' }]'}
        </>
      ),
    });
  }

  if (model.supersedesTx !== null) {
    entries.push({
      key: 'supersedes',
      main: (
        <>
          <Key>&quot;supersedes&quot;</Key>: <Str>{`"${truncateHash(model.supersedesTx)}"`}</Str>
        </>
      ),
    });
  }

  if (model.signedIdentity) {
    entries.push({
      key: 'sigs',
      main: (
        <>
          <Key>&quot;sigs&quot;</Key>: [<Dim>identity</Dim>]
        </>
      ),
    });
  }

  const lines: ReactNode[] = [];
  lines.push(<div key="open">{'{'}</div>);
  entries.forEach((entry, index) => {
    const isLast = index === entries.length - 1;
    lines.push(
      <div key={entry.key}>
        {'  '}
        {entry.main}
        {isLast ? null : ','}
      </div>,
    );
    entry.detail?.forEach((node, detailIndex) =>
      lines.push(
        <div key={`${entry.key}-detail-${detailIndex}`}>
          {'    '}
          {node}
        </div>,
      ),
    );
  });
  lines.push(<div key="close">{'}'}</div>);

  return (
    <pre
      data-testid="compose-preview-schematic"
      className="overflow-x-auto rounded-md bg-muted/40 p-3 font-mono text-xs leading-relaxed text-foreground"
    >
      {lines}
    </pre>
  );
}
