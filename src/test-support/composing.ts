// What a test composes, without a window.

import { expect, vi } from 'vitest';

import { useComposeStore } from '../stores/compose-store';
import { chosen } from './publishing';

// Attach files, and wait until they are read: until then there is nothing to price.
export async function attach(...names: readonly string[]): Promise<void> {
  useComposeStore.getState().addFiles(names.map(chosen));
  await vi.waitFor(() =>
    expect(useComposeStore.getState().files.every(({ status }) => status === 'done')).toBe(true),
  );
}
