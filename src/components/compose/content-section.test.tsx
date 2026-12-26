// @vitest-environment jsdom

// The files of a record: chosen in the dialog of the system, read by the core, and taken
// away again.

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import { useComposeStore } from '../../stores/compose-store';
import { answer, playCore } from '../../test-support/core';
import { renderWithIntl } from '../../test-support/intl';
import { chosen } from '../../test-support/publishing';
import { ContentSection } from './content-section';

const READ = { sha256_hex: 'a'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1024' };
const statuses = () =>
  screen.queryAllByTestId('compose-file-row').map((row) => row.getAttribute('data-status'));

beforeEach(() => {
  playCore({ pick_files: () => [chosen('doc.pdf')], hash_file: () => READ });
  useComposeStore.getState().reset();
});

afterEach(cleanup);

describe('the files of a record', () => {
  it('are chosen, read and taken away', async () => {
    renderWithIntl(<ContentSection isHeldOver={false} />);
    fireEvent.click(screen.getByTestId('compose-file-add'));
    await waitFor(() => expect(statuses()).toEqual(['done']));
    expect(useComposeStore.getState().files[0]).toMatchObject({
      name: 'doc.pdf',
      sha256Hex: READ.sha256_hex,
    });
    fireEvent.click(screen.getByTestId('compose-file-remove'));
    expect(statuses()).toEqual([]);
  });

  it('say so when one cannot be read', async () => {
    answer({ hash_file: () => Promise.reject({ code: 'file-unavailable', message: '' }) });
    renderWithIntl(<ContentSection isHeldOver={false} />);
    fireEvent.click(screen.getByTestId('compose-file-add'));
    await screen.findByTestId('compose-file-error');
    expect(statuses()).toEqual(['error']);
  });
});
