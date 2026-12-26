// @vitest-environment jsdom

import { cleanup, screen } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';

import { DepthState } from './row-state';
import { renderWithIntl } from '../test-support/intl';

afterEach(cleanup);

function stateFor(confirmations: string, always: boolean): string | null {
  renderWithIntl(<DepthState confirmations={confirmations} always={always} />);
  const state = screen.queryByTestId('row-state')?.dataset['state'] ?? null;
  cleanup();
  return state;
}

it('calls a record confirmed once its block is deep enough to stay', () => {
  for (const [confirmations, state] of [
    ['0', 'unconfirmed'],
    ['1', 'confirming'],
    ['14', 'confirming'],
    ['15', 'confirmed'],
    ['12345678', 'confirmed'],
    ['?', 'unconfirmed'],
    ['-1', 'unconfirmed'],
  ] as const) {
    expect(stateFor(confirmations, true), confirmations).toBe(state);
  }
});

it('says in a list only what is not settled', () => {
  expect(stateFor('15', false)).toBeNull();
  expect(stateFor('14', false)).toBe('confirming');
  expect(stateFor('0', false)).toBe('unconfirmed');
});
