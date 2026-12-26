// Per-identity deterministic 5×5 mirror-symmetric SVG identicon.
//
// DO NOT CHANGE — the projection convention is frozen. The same public-key hex
// MUST render the identical avatar here and in every other Label 309 surface
// (the web product included). Changing the hash or mask algorithm retroactively
// re-skins every identity's visual signature across the whole ecosystem, so
// this is a correctness contract, not a style choice.
//
// The component is key-agnostic: it projects whatever string it's given. Two
// input conventions are in use across the product, and BOTH must always pass
// the FULL lowercase hex of the respective public key (never a display form
// like `age1…` or an `ed25519:` prefix), or the artwork won't match between
// surfaces:
//   (a) Ed25519 pubkey hex → the signing-identity avatar (who signed).
//   (b) X25519 / X-Wing pubkey hex → the receive-address verification avatar
//       (so a sender can visually confirm a pasted receive address).

import { createElement, type ReactElement } from 'react';

import { cn } from '../lib/cn';

export type FingerprintSize = 16 | 20 | 24 | 28 | 32 | 40 | 48 | 64;

interface FingerprintBaseProps {
  value: string;
  size?: FingerprintSize;
  className?: string;
}

// A Fingerprint is EITHER a named standalone image OR a decorative echo, and the
// caller must say which — there is no English default that could silently ship an
// untranslated accessible name.
//
//   - `ariaLabel` — the avatar is the primary/standalone representation of an
//     entity that adjacent visible text does not already name (a detail-header
//     signer mosaic, an identity key card, a generate preview). Renders
//     `role="img"` + the localized name.
//   - `decorative` — adjacent visible text already names the same entity (a list
//     row/option/pill that shows the sender/contact/identity label or the signer
//     hex beside it). Renders `aria-hidden` with no accessible name, so assistive
//     tech does not announce the identicon on top of the text that already names
//     the entity.
//
// Both hex conventions still apply: pass the FULL lowercase pubkey hex (never an
// `age1…` display form or an `ed25519:` prefix) so the artwork matches across
// surfaces.
export type FingerprintProps = FingerprintBaseProps &
  ({ ariaLabel: string; decorative?: never } | { decorative: true; ariaLabel?: never });

// FNV-1a-like accumulator; byte-stable across runtimes. The `| 0` coerces to a
// signed 32-bit int every step so the rollover matches exactly on any engine.
export function hueFromKey(hex: string): number {
  let h = 0;
  for (let i = 0; i < hex.length; i++) {
    h = (h * 31 + hex.charCodeAt(i)) | 0;
  }
  return Math.abs(h) % 360;
}

// 15 unique cells (5 rows × 3 left-or-center columns) laid out row-major:
//   row 0: col0, col1, col2
//   row 1: col0, col1, col2
//   …
//   row 4: col0, col1, col2
// Columns 3 and 4 are mirrors of columns 1 and 0 at render time. An empty
// input yields an all-off mask (a blank tile) rather than throwing.
export function cellMaskFromKey(hex: string): boolean[] {
  if (hex.length === 0) {
    return Array.from({ length: 15 }, () => false);
  }
  let h = 0;
  const cells: boolean[] = [];
  for (let i = 0; i < 15; i++) {
    h = (h * 31 + hex.charCodeAt(i % hex.length)) | 0;
    cells.push(((h >> 3) & 1) === 1);
  }
  return cells;
}

export function Fingerprint(props: FingerprintProps): ReactElement {
  const { value, size = 32, className } = props;
  const hue = hueFromKey(value);
  const mask = cellMaskFromKey(value);
  const bg = `hsl(${hue} 70% 96%)`;
  const fill = `hsl(${hue} 65% 45%)`;
  const cellSize = 1;
  const grid = 5;

  const cells = mask.flatMap((on, idx): ReactElement[] => {
    if (!on) return [];
    const row = Math.floor(idx / 3);
    const col = idx % 3;
    const mirrorCol = grid - 1 - col;
    const primary = createElement('rect', {
      key: `${idx}:primary`,
      x: col,
      y: row,
      width: cellSize,
      height: cellSize,
      fill,
    });

    if (col === mirrorCol) {
      return [primary];
    }

    return [
      primary,
      createElement('rect', {
        key: `${idx}:mirror`,
        x: mirrorCol,
        y: row,
        width: cellSize,
        height: cellSize,
        fill,
      }),
    ];
  });

  // A named fingerprint is an image with an accessible name; a decorative one is
  // hidden from assistive tech (adjacent text already names the entity). The
  // stable `data-fingerprint` hook lets callers and tests locate the mosaic in
  // either mode without depending on the accessible name being present.
  const accessibility = props.decorative
    ? { 'aria-hidden': true }
    : { role: 'img', 'aria-label': props.ariaLabel };

  return createElement(
    'svg',
    {
      xmlns: 'http://www.w3.org/2000/svg',
      viewBox: `0 0 ${grid} ${grid}`,
      width: size,
      height: size,
      'data-fingerprint': '',
      ...accessibility,
      // Always square — never rounded. Rounding clips the corner cells of the
      // 5×5 mosaic, and a fixed radius reads as a near-circle at 16px but a
      // barely-rounded square at 48px, so the same identity would look like a
      // different shape on every surface. A hard square keeps the full glyph
      // visible and identical everywhere it appears.
      className: cn('rounded-none', className),
      shapeRendering: 'crispEdges',
    },
    createElement('rect', { x: 0, y: 0, width: grid, height: grid, fill: bg }),
    ...cells,
  );
}
