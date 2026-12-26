// @vitest-environment jsdom

// Merkle-section behaviour: picked files become leaf rows hashed in the core, a
// failed hash surfaces the row error, removal drops the leaf, the hash-each-line
// switch locks while file leaves are attached, and the section stays put in every privacy mode (the batch is
// an additive `merkle[]` peer, never suspended by sealing).
// Assertions are on store state and data hooks, never on copy or CSS.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { HashFileDto } from '../../bindings';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
}));

// The file-leaves editor registers a position-scoped drop zone; mock the
// webview so the listener registers without a real Tauri runtime. Drop
// hit-testing itself is covered by the dedicated drop-zone test.
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: () => Promise.resolve(() => {}),
  }),
}));

// Import AFTER the mock is registered.
import { chosen } from '../../test-support/publishing';
import { openScreen } from '../../test-support/screen';
import { useComposeStore } from '../../stores/compose-store';
import { MerkleSection } from './merkle-section';

const FILE_DIGEST = 'c'.repeat(64);

function hashFileDto(): HashFileDto {
  return { sha256_hex: FILE_DIGEST, blake2b256_hex: 'b'.repeat(64), size: '1024' };
}

// Route specific command names; the rest resolve to null.
function routeCommands(handlers: Record<string, (args?: unknown) => unknown>): void {
  invokeMock.mockImplementation((cmd: string, args?: unknown) => {
    const handler = handlers[cmd];
    return Promise.resolve(handler ? handler(args) : null);
  });
}

beforeEach(() => {
  invokeMock.mockReset();
  routeCommands({});
  useComposeStore.getState().reset();
  // The Merkle section is orthogonal to the privacy mode (it renders in every
  // mode), so these tests just enable the batch; the sealing test below switches
  // modes itself to prove the section stays put.
  useComposeStore.getState().setMerkleEnabled(true);
});

afterEach(() => {
  cleanup();
});

describe('MerkleSection file leaves', () => {
  it('picking files adds a row that hashes in the core and becomes a leaf', async () => {
    routeCommands({
      pick_files: () => [chosen('leaf.bin')],
      hash_file: () => hashFileDto(),
    });
    openScreen(<MerkleSection />);

    fireEvent.click(screen.getByTestId('compose-merkle-file-add'));

    await waitFor(() => {
      expect(screen.getByTestId('compose-merkle-file-row').getAttribute('data-status')).toBe(
        'done',
      );
    });
    expect(invokeMock).toHaveBeenCalledWith('pick_files', undefined);
    expect(invokeMock).toHaveBeenCalledWith('hash_file', { file: chosen('leaf.bin').id });
    // Its digest becomes the leaf.
    expect(useComposeStore.getState().merkleFiles[0]?.sha256Hex).toBe(FILE_DIGEST);
  });

  it('a failing hash lands the row in the error state', async () => {
    routeCommands({
      pick_files: () => [chosen('gone.bin')],
      hash_file: () => Promise.reject({ code: 'file-unavailable', message: 'gone' }),
    });
    openScreen(<MerkleSection />);

    fireEvent.click(screen.getByTestId('compose-merkle-file-add'));

    await waitFor(() => {
      expect(screen.getByTestId('compose-merkle-file-row').getAttribute('data-status')).toBe(
        'error',
      );
    });
    expect(screen.getByTestId('compose-merkle-file-error')).not.toBeNull();
    expect(useComposeStore.getState().merkleFiles[0]?.status).toBe('error');
  });

  it('removing a row drops the file leaf from the store', async () => {
    routeCommands({
      pick_files: () => [chosen('leaf.bin')],
      hash_file: () => hashFileDto(),
    });
    openScreen(<MerkleSection />);

    fireEvent.click(screen.getByTestId('compose-merkle-file-add'));
    await waitFor(() => {
      expect(screen.getByTestId('compose-merkle-file-row').getAttribute('data-status')).toBe(
        'done',
      );
    });

    fireEvent.click(screen.getByTestId('compose-merkle-file-remove'));
    expect(screen.queryByTestId('compose-merkle-file-row')).toBeNull();
    expect(useComposeStore.getState().merkleFiles).toEqual([]);
  });

  it('the hash-each-line switch turns off and locks while file leaves are attached', async () => {
    routeCommands({
      pick_files: () => [chosen('leaf.bin')],
      hash_file: () => hashFileDto(),
    });
    useComposeStore.getState().setHashEachLine(true);
    openScreen(<MerkleSection />);

    const switchButton = (): HTMLButtonElement =>
      screen.getByTestId('compose-merkle-hash-each-line') as HTMLButtonElement;
    expect(switchButton().disabled).toBe(false);

    fireEvent.click(screen.getByTestId('compose-merkle-file-add'));
    await waitFor(() => {
      expect(screen.queryByTestId('compose-merkle-file-row')).not.toBeNull();
    });

    // Attaching a file leaf forced the flag off and locked the switch.
    expect(useComposeStore.getState().hashEachLine).toBe(false);
    expect(switchButton().disabled).toBe(true);

    fireEvent.click(screen.getByTestId('compose-merkle-file-remove'));
    expect(switchButton().disabled).toBe(false);
  });

  it('the section stays put while sealing: file rows and controls remain, never suspended', async () => {
    // Switching to a sealing mode leaves the whole section (toggle, file rows,
    // controls) in place: the batch is an additive `merkle[]` peer, orthogonal to
    // the privacy mode, so there is no suspension note that replaces it.
    routeCommands({
      pick_files: () => [chosen('leaf.bin')],
      hash_file: () => hashFileDto(),
    });
    openScreen(<MerkleSection />);

    fireEvent.click(screen.getByTestId('compose-merkle-file-add'));
    await waitFor(() => {
      expect(screen.queryByTestId('compose-merkle-file-row')).not.toBeNull();
    });

    useComposeStore.getState().setSealMode('people');
    await waitFor(() => {
      expect(useComposeStore.getState().sealMode).toBe('people');
    });
    // The section, its file row, and the add control all remain; nothing suspended.
    expect(screen.queryByTestId('compose-merkle-suspended')).toBeNull();
    expect(screen.queryByTestId('compose-merkle-file-row')).not.toBeNull();
    expect(screen.queryByTestId('compose-merkle-file-add')).not.toBeNull();
  });
});

describe('MerkleSection manifest publicity', () => {
  it('the manifest toggle defaults on and hides the private warning; toggling off flips the store and reveals it', () => {
    openScreen(<MerkleSection />);

    // A fresh batch uploads the manifest by default — no private-manifest caution.
    expect(screen.getByTestId('compose-merkle-manifest').getAttribute('data-state')).toBe(
      'checked',
    );
    expect(screen.queryByTestId('compose-merkle-private-warning')).toBeNull();
    expect(useComposeStore.getState().merkleUploadManifest).toBe(true);

    fireEvent.click(screen.getByTestId('compose-merkle-manifest'));
    expect(useComposeStore.getState().merkleUploadManifest).toBe(false);
    expect(screen.getByTestId('compose-merkle-private-warning')).not.toBeNull();
    // The save escape hatch appears with the private manifest.
    expect(screen.getByTestId('compose-merkle-manifest-save')).not.toBeNull();
  });

  it('the private-manifest save button is disabled with no leaves and enabled once a leaf is typed', () => {
    openScreen(<MerkleSection />);
    fireEvent.click(screen.getByTestId('compose-merkle-manifest'));

    const saveButton = (): HTMLButtonElement =>
      screen.getByTestId('compose-merkle-manifest-save') as HTMLButtonElement;
    // Nothing to save yet.
    expect(saveButton().disabled).toBe(true);

    fireEvent.change(screen.getByTestId('compose-merkle-leaves'), {
      target: { value: 'aa'.repeat(32) },
    });
    expect(saveButton().disabled).toBe(false);
  });

  it('a list cannot be saved while one of its files is still being read', async () => {
    let read: (file: HashFileDto) => void = () => {};
    routeCommands({ hash_file: () => new Promise((resolve) => (read = resolve)) });
    openScreen(<MerkleSection />);
    fireEvent.click(screen.getByTestId('compose-merkle-manifest'));
    fireEvent.change(screen.getByTestId('compose-merkle-leaves'), {
      target: { value: 'aa'.repeat(32) },
    });
    act(() => useComposeStore.getState().addMerkleFiles([chosen('leaf.bin')]));
    const canSave = (): boolean =>
      !screen.getByTestId<HTMLButtonElement>('compose-merkle-manifest-save').disabled;
    expect(canSave()).toBe(false);
    await expect(useComposeStore.getState().saveMerkleManifest()).resolves.toBeNull();
    await act(async () => read(hashFileDto()));
    await waitFor(() => expect(canSave()).toBe(true));
  });

  it('saving the manifest invokes the core with the batch leaves and confirms the saved file', async () => {
    routeCommands({
      save_merkle_manifest: () => ({
        written: true,
        path_basename: 'label309-merkle-manifest.cbor',
        bytes_written: '96',
      }),
    });
    openScreen(<MerkleSection />);
    fireEvent.click(screen.getByTestId('compose-merkle-manifest'));
    fireEvent.change(screen.getByTestId('compose-merkle-leaves'), {
      target: { value: 'aa'.repeat(32) },
    });

    fireEvent.click(screen.getByTestId('compose-merkle-manifest-save'));

    const told = await screen.findByTestId('toast');
    expect(told.getAttribute('data-tone')).toBe('done');
    expect(told.textContent).toContain('label309-merkle-manifest.cbor');
    expect(invokeMock).toHaveBeenCalledWith('save_merkle_manifest', {
      batch: {
        files: [],
        text: 'aa'.repeat(32),
        hash_each_line: false,
        upload_manifest: false,
      },
    });
  });
});
