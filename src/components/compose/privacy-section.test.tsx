// @vitest-environment jsdom

// Who can open the files: one choice of four, each with what belongs to it.

import { act, cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import { useComposeStore } from '../../stores/compose-store';
import { useContactsStore } from '../../stores/contacts-store';
import { playCore } from '../../test-support/core';
import { chosen } from '../../test-support/publishing';
import { openScreen } from '../../test-support/screen';
import { NOTHING_TYPED } from '../vault-fields';
import { PrivacySection } from './privacy-section';

const form = () => useComposeStore.getState();
const press = (testId: string) => fireEvent.click(screen.getByTestId(testId));
const isThere = (testId: string) => screen.queryByTestId(testId) !== null;

// What belongs to one mode and to no other.
const DETAILS = {
  people: 'compose-recipient-input',
  passphrase: 'compose-passphrase',
  public: 'compose-public-warning',
};

beforeEach(() => {
  playCore({
    list_identities: () => [],
    list_contacts: () => [],
    hash_file: () => ({ sha256_hex: 'a'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' }),
  });
  form().reset();
  useContactsStore.setState(useContactsStore.getInitialState());
  openScreen(<PrivacySection passphrase={NOTHING_TYPED} onPassphraseChange={vi.fn()} />);
});

afterEach(cleanup);

describe('who can open the files', () => {
  it('are people by default, and every other choice shows what belongs to it', () => {
    const checked = () =>
      screen
        .getAllByRole('radio')
        .filter((radio) => radio.getAttribute('data-state') === 'checked')
        .map(({ dataset }) => dataset['testid']);
    const shown = () =>
      Object.entries(DETAILS)
        .filter(([, testId]) => isThere(testId))
        .map(([mode]) => mode);
    expect(checked()).toContain('compose-privacy-people');
    expect(shown()).toEqual(['people']);
    for (const mode of ['public', 'passphrase', 'hashes-only', 'people'] as const) {
      press(`compose-privacy-${mode}`);
      expect(form().sealMode).toBe(mode);
      expect(checked()).toContain(`compose-privacy-${mode}`);
      expect(shown()).toEqual(mode === 'hashes-only' ? [] : [mode]);
    }
  });

  it('are not those of a list of hashes, which is never encrypted', () => {
    expect(isThere('compose-list-not-encrypted')).toBe(false);
    act(() => form().setMerkleEnabled(true));
    expect(isThere('compose-list-not-encrypted')).toBe(true);
    // Files are, whatever else is published with them.
    act(() => form().addFiles([chosen('a.bin')]));
    expect(isThere('compose-list-not-encrypted')).toBe(false);
  });

  it('are named when their address in the contacts has changed, as long as it matters', () => {
    const readdressed = [
      { ed25519Pub: 'a1'.repeat(32), label: 'Ada', isGone: false },
      { ed25519Pub: 'b1'.repeat(32), label: 'Bob', isGone: true },
    ];
    act(() => useComposeStore.setState({ readdressed }));
    const [changed, gone] = ['compose-readdressed', 'compose-unaddressed'].map(
      (testId) => screen.getByTestId(testId).textContent,
    );
    expect([changed?.includes('Ada'), changed?.includes('Bob')]).toEqual([true, false]);
    expect([gone?.includes('Ada'), gone?.includes('Bob')]).toEqual([false, true]);
    press('compose-privacy-public');
    expect(isThere('compose-readdressed')).toBe(false);
    expect(isThere('compose-unaddressed')).toBe(false);
  });

  it('include the author, unless they do not want that', () => {
    expect(form().sealToSelf).toBe(true);
    press('compose-self-copy');
    // That leaves nobody, which stands in the way of a publish, but is no other mode.
    expect(form()).toMatchObject({ sealToSelf: false, sealMode: 'people' });
    press('compose-self-copy');
    expect(form().sealToSelf).toBe(true);
  });

  it('are protected against quantum computers unless the user prefers otherwise', () => {
    expect(form().schemePreference).toBe('mlkem768x25519');
    press('compose-scheme-classical');
    expect(form().schemePreference).toBe('x25519');
    press('compose-scheme-pqc');
    expect(form().schemePreference).toBe('mlkem768x25519');
  });

  it('are everyone only when the user confirms that, for files there are', () => {
    press('compose-privacy-public');
    expect(isThere('compose-public-ack')).toBe(false);
    act(() => form().addFiles([chosen('a.bin')]));
    press('compose-public-ack');
    expect(form().publicAck).toBe(true);
  });
});
