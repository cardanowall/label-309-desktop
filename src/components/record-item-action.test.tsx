// @vitest-environment jsdom

// The shared per-item action resolver: given an item shape and a surface
// context, it must return the ONE correct open control so the Inbox, Explorer,
// and Sent never drift. Which path it is shows in the command it calls.

import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';
import type {
  EnvelopeDto_Serialize,
  InboxRecipientDto,
  ItemDetailDto_Serialize,
} from '../bindings';

const invokeMock = vi.fn((_cmd: string, _args?: unknown) => new Promise(() => {}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
  convertFileSrc: (token: string, protocol: string) => `${protocol}://localhost/${token}`,
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { RecordItemAction, type ItemActionContext } from './record-item-action';
import { useLockStore } from '../stores/lock-store';
import { renderWithIntl } from '../test-support/intl';

const TX = 'ab'.repeat(32);

function envelope(overrides: Partial<EnvelopeDto_Serialize> = {}): EnvelopeDto_Serialize {
  return {
    scheme: '1',
    aead: 'chacha20poly1305',
    kem: 'x25519',
    nonce_hex: 'ab'.repeat(12),
    slot_count: '1',
    has_passphrase: false,
    opaque: false,
    ...overrides,
  };
}

function item(overrides: Partial<ItemDetailDto_Serialize> = {}): ItemDetailDto_Serialize {
  return {
    item_idx: 0,
    hashes: [{ alg: 'sha2-256', digest_hex: 'cd'.repeat(32) }],
    uris: [],
    envelope: null,
    ...overrides,
  };
}

const RECIPIENT: InboxRecipientDto = {
  identity_id: 'id-1',
  item_idx: 0,
  slot_idx: '0',
};

function renderAction(
  it_: ItemDetailDto_Serialize,
  context: ItemActionContext,
  { recipient, isLocked = false }: { recipient?: InboxRecipientDto; isLocked?: boolean } = {},
): void {
  useLockStore.setState({ unlocked: !isLocked });
  renderWithIntl(
    <RecordItemAction
      item={it_}
      context={context}
      record={{ tx_hash: TX, sha256: 'cc'.repeat(32) }}
      recipient={recipient}
    />,
  );
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe('RecordItemAction resolver', () => {
  it('routes a passphrase-sealed item to the passphrase-open control in every context', () => {
    const passItem = item({ envelope: envelope({ has_passphrase: true, kem: null }) });
    for (const ctx of ['inbox', 'explorer', 'sent'] as const) {
      renderAction(passItem, ctx);
      expect(screen.getByTestId('record-item-open-passphrase-0')).not.toBeNull();
      // Not the public or recipient control.
      expect(screen.queryByTestId('file-open')).toBeNull();
      cleanup();
    }
  });

  it('opens a public item with stored content for anyone, in every context', () => {
    const pubItem = item({ envelope: null, uris: ['ar://' + 'a'.repeat(43)] });
    for (const ctx of ['inbox', 'explorer', 'sent'] as const) {
      invokeMock.mockClear();
      // A public file needs no key, so a locked vault does not matter.
      renderAction(pubItem, ctx, { isLocked: true });
      fireEvent.click(screen.getByTestId('file-open'));
      expect(invokeMock).toHaveBeenCalledWith('open_public_item', {
        downloadId: expect.any(String),
        record: { tx_hash: TX, sha256: 'cc'.repeat(32) },
        itemIdx: 0,
        locks: 0,
      });
      cleanup();
    }
  });

  it('opens an item sealed to the user with the key of the matched identity', () => {
    const sealed = item({ envelope: envelope({ has_passphrase: false }) });
    renderAction(sealed, 'inbox', { recipient: { ...RECIPIENT, slot_idx: '3' } });
    fireEvent.click(screen.getByTestId('file-open'));
    expect(invokeMock).toHaveBeenCalledWith('open_inbox_item', {
      downloadId: expect.any(String),
      key: {
        record: { tx_hash: TX, sha256: 'cc'.repeat(32) },
        item_idx: 0,
        slot_idx: 3,
        identity_id: 'id-1',
      },
      locks: 0,
    });
  });

  it('does not offer a sealed item while the vault is locked', () => {
    const sealed = item({ envelope: envelope({ has_passphrase: false }) });
    renderAction(sealed, 'inbox', { recipient: RECIPIENT, isLocked: true });
    expect((screen.getByTestId('file-open') as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByTestId('opened-file-save') as HTMLButtonElement).disabled).toBe(true);
  });

  it('shows no per-item control for a recipient-sealed item not addressed to a held identity', () => {
    // Inbox with no matched recipient: the item is addressed to others — no
    // decrypt slot, and (no passphrase, sealed so not public) no other path.
    const sealed = item({ envelope: envelope({ has_passphrase: false }) });
    renderAction(sealed, 'inbox');
    expect(screen.queryByTestId('file-open')).toBeNull();
  });

  it('shows no per-item control for a recipient-sealed item in the Explorer (public verifier)', () => {
    const sealed = item({ envelope: envelope({ has_passphrase: false }) });
    renderAction(sealed, 'explorer');
    expect(screen.queryByTestId('file-open')).toBeNull();
    expect(screen.queryByTestId('record-item-open-passphrase-0')).toBeNull();
  });

  it('directs to the Inbox for a recipient-sealed item in Sent (the sender holds no per-item match)', () => {
    const sealed = item({ envelope: envelope({ has_passphrase: false }) });
    renderAction(sealed, 'sent');
    const note = screen.getByTestId('record-item-sealed-from-inbox-0');
    expect(note.getAttribute('role')).toBe('note');
    // Never the decrypt / passphrase / public controls.
    expect(screen.queryByTestId('file-open')).toBeNull();
    expect(screen.queryByTestId('record-item-open-passphrase-0')).toBeNull();
  });

  it('offers nothing for a file sealed in a way this version cannot open', () => {
    const unknown = item({
      envelope: envelope({ opaque: true }),
      uris: ['ar://' + 'a'.repeat(43)],
    });
    for (const ctx of ['inbox', 'explorer', 'sent'] as const) {
      renderAction(unknown, ctx, { recipient: RECIPIENT });
      expect(document.querySelector('button')).toBeNull();
      expect(screen.queryByTestId('record-item-sealed-from-inbox-0')).toBeNull();
      cleanup();
    }
  });

  it('offers nothing where only the hash was published', () => {
    const hashOnly = item({ envelope: null, uris: [] });
    for (const ctx of ['inbox', 'explorer', 'sent'] as const) {
      renderAction(hashOnly, ctx);
      expect(document.querySelector('button')).toBeNull();
      cleanup();
    }
  });
});
