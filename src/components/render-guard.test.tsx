// @vitest-environment jsdom

import { cleanup, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { RenderGuard } from './render-guard';
import { renderWithIntl } from '../test-support/intl';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
// React writes every error it caught to the console.
beforeEach(() => void vi.spyOn(console, 'error').mockImplementation(() => {}));

let isBroken = true;
function Part() {
  if (isBroken) throw new Error('cannot be drawn');
  return <p data-testid="part" />;
}

it('keeps the rest of the window, and draws the part again when asked to', () => {
  isBroken = true;
  renderWithIntl(
    <>
      <p data-testid="rest" />
      <RenderGuard>
        <Part />
      </RenderGuard>
    </>,
  );
  expect(screen.getByRole('alert')).toBeDefined();
  expect(screen.getByTestId('rest')).toBeDefined();

  isBroken = false;
  fireEvent.click(screen.getByTestId('render-retry'));
  expect(screen.getByTestId('part')).toBeDefined();
  expect(screen.queryByRole('alert')).toBeNull();
});
