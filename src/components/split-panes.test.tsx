// @vitest-environment jsdom

// There is no layout in jsdom, so which width a pane gets is seen in the browser only. What
// is seen here is what the panes are told and that the divider can be reached.

import { cleanup, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it } from 'vitest';

import '../test-support/jsdom-polyfills';
import { SplitPanes } from './split-panes';
import { renderWithIntl } from '../test-support/intl';

afterEach(cleanup);
beforeEach(() => localStorage.clear());

function panes(): void {
  renderWithIntl(
    <SplitPanes
      storageId="shell"
      width={{ usual: 232, min: 208, max: 360 }}
      restMin={420}
      dividerTestId="divider"
      first={<p>first</p>}
      rest={<p>rest</p>}
    />,
  );
}

it('shows both panes and a divider for the keyboard between them', () => {
  panes();
  expect(screen.getByText('first')).toBeDefined();
  expect(screen.getByText('rest')).toBeDefined();
  const divider = screen.getByRole('separator');
  expect(divider.tabIndex).toBe(0);
  expect(divider.getAttribute('aria-controls')).toBe('shell-first');
});

it('keeps no width the user did not choose', () => {
  panes();
  cleanup();
  expect(localStorage).toHaveLength(0);
});
