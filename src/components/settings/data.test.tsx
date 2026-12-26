// @vitest-environment jsdom

import { cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);

import { answer, playCore } from '../../test-support/core';
import { openScreen } from '../../test-support/screen';
import { DataSettings } from './data';

const size = async () => (await screen.findByTestId('settings-cache-size')).textContent;
const button = () => screen.getByTestId('settings-cache-clear') as HTMLButtonElement;

afterEach(cleanup);

it('deletes the downloaded files, and there is nothing to delete then', async () => {
  let kept = '1500000';
  playCore({
    get_cache_size: () => kept,
    clear_cache: () => {
      kept = '0';
      return null;
    },
  });
  openScreen(<DataSettings />);
  expect(await size()).toBe('1.5 MB');
  fireEvent.click(button());
  await waitFor(async () => expect(await size()).toBe('0 bytes'));
  expect(button().disabled).toBe(true);
  expect(screen.getByTestId('toast').dataset['tone']).toBe('done');
});

it('says what is still there when they could not be deleted', async () => {
  playCore({
    get_cache_size: () => '1500000',
    clear_cache: () => {
      throw { code: 'internal', message: 'x' };
    },
  });
  openScreen(<DataSettings />);
  await size();
  // Some of them went before it failed.
  answer({ get_cache_size: () => '700000' });
  fireEvent.click(button());
  expect((await screen.findByTestId('toast')).dataset['tone']).toBe('problem');
  await waitFor(async () => expect(await size()).toBe('700 kB'));
  expect(button().disabled).toBe(false);
});
