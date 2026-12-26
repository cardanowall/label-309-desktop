// @vitest-environment jsdom

// The licences of others as the user gets to them: something is always open, what is typed
// narrows the list, and what is chosen is shown with all of its texts.

import { cleanup, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../../test-support/core')).listening);
vi.mock('../../licenses.json', () => ({
  default: {
    components: [
      { name: 'cbor', version: '1.0.0', license: 'MIT', source: 'https://a.example', texts: ['m'] },
      {
        name: 'cbor',
        version: '2.0.0',
        license: 'MIT OR Apache-2.0',
        source: 'https://b.example',
        texts: ['m', 'a'],
      },
      { name: 'Letters', license: 'OFL-1.1', source: 'https://c.example', texts: ['o'] },
    ],
    texts: { m: 'The MIT text', a: 'The Apache text', o: 'The OFL text' },
  },
}));

import { LicensesRow } from './licenses';
import { playCore } from '../../test-support/core';
import { openScreen, typeInto } from '../../test-support/screen';

const rows = (): HTMLElement[] => screen.queryAllByTestId('license-row');
const shown = (): string[] =>
  [...screen.getByTestId('license-texts').querySelectorAll('pre')].map((it) => it.textContent);

beforeEach(async () => {
  playCore();
  openScreen(<LicensesRow />);
  fireEvent.click(screen.getByTestId('settings-licenses-show'));
  await waitFor(() => expect(rows()).toHaveLength(3));
});
afterEach(cleanup);

describe('the licences of others', () => {
  it('are shown whole, for each version and with the place of the source code', () => {
    expect(shown()).toEqual(['The MIT text']);
    fireEvent.click(rows()[1]!);
    expect(shown()).toEqual(['The MIT text', 'The Apache text']);
    within(screen.getByTestId('license-texts')).getByText('https://b.example');
  });

  it('are found by the name and by the licence', () => {
    typeInto('licenses-search', 'cbor apache');
    expect(rows()).toHaveLength(1);
    expect(shown()).toHaveLength(2);
    typeInto('licenses-search', 'ofl');
    expect(shown()).toEqual(['The OFL text']);
    typeInto('licenses-search', 'nobody');
    expect(rows()).toEqual([]);
    expect(screen.queryByTestId('license-texts')).toBeNull();
  });
});
