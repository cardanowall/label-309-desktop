// @vitest-environment jsdom

// The versions of a record. Anybody can say they replace a record, so what is told apart
// here is what the core knows to be signed by the same key, and what it does not.

import { cleanup, fireEvent, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { SupersedeGraph } from './supersede-graph';
import type { SupersedeGraphDto_Serialize, SupersedeNodeDto_Serialize } from '../bindings';
import { useExplorerStore } from '../stores/explorer-store';
import { useRouteStore } from '../stores/route-store';
import { playCore } from '../test-support/core';
import { openScreen } from '../test-support/screen';

const OLD = 'd'.repeat(64);
const NEW = 'a'.repeat(64);
const NEWER = '9'.repeat(64);
const FOREIGN = 'b'.repeat(64);
const SIGNER = 'e'.repeat(64);
const OTHER_SIGNER = 'f'.repeat(64);

function node(
  txHash: string,
  overrides: Partial<SupersedeNodeDto_Serialize> = {},
): SupersedeNodeDto_Serialize {
  return {
    tx_hash: txHash,
    block_height: '100',
    num_confirmations: '5',
    signer_ed25519: null,
    shared_signers: [],
    present: true,
    ...overrides,
  };
}

function open(overrides: Partial<SupersedeGraphDto_Serialize>): void {
  openScreen(
    <SupersedeGraph
      graph={{
        center: node('c'.repeat(64)),
        predecessor: null,
        successors: [],
        more_successors: false,
        ...overrides,
      }}
    />,
  );
}

// The keys that a version is shown to have in common with the record.
const signersOf = (testId: string) =>
  within(screen.getByTestId(testId))
    .queryAllByTestId(`${testId}-signer`)
    .map((signer) => within(signer).getByTitle(/^[0-9a-f]{64}$/).title);

const has = (testId: string) => screen.queryByTestId(testId) !== null;

beforeEach(() => playCore({ list_identities_labeled: () => [], list_contacts: () => [] }));
afterEach(cleanup);

describe('SupersedeGraph', () => {
  it('names the keys that signed both, for each may name another version', () => {
    open({
      predecessor: node(OLD, { shared_signers: [SIGNER, OTHER_SIGNER] }),
      successors: [
        node(NEW, { shared_signers: [SIGNER] }),
        node(NEWER, { shared_signers: [OTHER_SIGNER] }),
        node(FOREIGN),
      ],
    });
    expect(signersOf('supersede-predecessor')).toEqual([SIGNER, OTHER_SIGNER]);
    expect(signersOf(`supersede-successor-${NEW}`)).toEqual([SIGNER]);
    expect(signersOf(`supersede-successor-${NEWER}`)).toEqual([OTHER_SIGNER]);
    expect(signersOf(`supersede-successor-${FOREIGN}`)).toEqual([]);
  });

  it('warns only when more than one says it replaces the record', () => {
    open({ successors: [node(NEW)] });
    expect(has('supersede-competing')).toBe(false);
    cleanup();
    open({ successors: [node(NEW), node(FOREIGN)] });
    expect(has('supersede-competing')).toBe(true);
  });

  it('says when more claim to replace the record than are listed', () => {
    open({ successors: [node(NEW)] });
    expect(has('supersede-more')).toBe(false);
    cleanup();
    open({ successors: [node(NEW)], more_successors: true });
    expect(has('supersede-more')).toBe(true);
  });

  it('shows another version in the explorer, when this device has it', () => {
    playCore({ content_hash_search: () => [] });
    open({ predecessor: node(OLD, { present: false }), successors: [node(NEW)] });
    expect(has('supersede-predecessor-not-stored')).toBe(true);
    expect(has('supersede-predecessor-show')).toBe(false);

    fireEvent.click(screen.getByTestId(`supersede-successor-${NEW}-show`));
    expect(useExplorerStore.getState().search).toBe(NEW);
    expect(useRouteStore.getState().route).toBe('explorer');
  });

  it('is not there for a record with no other versions', () => {
    open({});
    expect(has('supersede-graph')).toBe(false);
  });
});
