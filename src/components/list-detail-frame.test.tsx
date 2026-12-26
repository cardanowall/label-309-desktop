// @vitest-environment jsdom

import { cleanup, fireEvent, screen } from '@testing-library/react';
import { useState, type ReactElement } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import '../test-support/jsdom-polyfills';
import { ListDetailFrame } from './list-detail-frame';
import { RowList } from './row-list';
import { useRouteStore } from '../stores/route-store';
import { renderWithIntl } from '../test-support/intl';

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const show = (): void =>
  void renderWithIntl(
    <ListDetailFrame
      onClose={null}
      listAriaLabel="Records list"
      detailAriaLabel="Records detail"
      list={<p>rows</p>}
      detail={<p>record</p>}
    />,
  );

it('has two named parts, and between them a divider that the keyboard can move', () => {
  show();
  expect(screen.getByRole('region', { name: 'Records list' }).textContent).toContain('rows');
  expect(screen.getByRole('region', { name: 'Records detail' }).textContent).toContain('record');
  expect(screen.getByRole('separator').tabIndex).toBe(0);
});

it('gives the focus to the name of the screen when the user has just come to it, and only then', () => {
  show();
  expect(document.activeElement).toBe(document.body);
  cleanup();
  useRouteStore.getState().navigate('sent');
  show();
  expect(document.activeElement).toBe(screen.getByTestId('route-heading'));
});

function Rows(): ReactElement {
  const [open, setOpen] = useState<string | null>(null);
  return (
    <ListDetailFrame
      listAriaLabel="Records list"
      detailAriaLabel="Records detail"
      onClose={open === null ? null : () => setOpen(null)}
      list={['a', 'b'].map((row) => (
        <button key={row} type="button" onClick={() => setOpen(row)}>
          {row}
        </button>
      ))}
      detail={<p>{open}</p>}
    />
  );
}

it('goes back to the row that was open, where there is no room for both', () => {
  const media = { matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() };
  vi.stubGlobal('matchMedia', () => media);
  renderWithIntl(<Rows />);
  expect(screen.queryByTestId('back-to-list')).toBeNull();
  const row = screen.getByRole('button', { name: 'b' });
  row.focus();
  fireEvent.click(row);
  // The list is not on the screen now, and neither is what had the focus in it.
  const back = screen.getByTestId('back-to-list');
  expect(document.activeElement).toBe(back);
  fireEvent.click(back);
  expect(screen.queryByTestId('back-to-list')).toBeNull();
  expect(document.activeElement).toBe(row);
});

it('is walked through without opening a row, where there is no room for both', () => {
  const media = { matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() };
  vi.stubGlobal('matchMedia', () => media);
  const onSelect = vi.fn();
  renderWithIntl(
    <ListDetailFrame
      onClose={null}
      listAriaLabel="Records list"
      detailAriaLabel="Records detail"
      list={
        <RowList
          rows={['a', 'b']}
          idOf={(row) => row}
          renderRow={(row, props) => (
            <li key={row} {...props}>
              {row}
            </li>
          )}
          selectedId={null}
          onSelect={onSelect}
          label="Rows"
          empty={null}
          testId="rows"
        />
      }
      detail={null}
    />,
  );
  screen.getByRole('listbox').focus();
  for (const key of ['ArrowDown', 'ArrowDown']) {
    fireEvent.keyDown(document.activeElement!, { key });
  }
  expect(document.activeElement?.textContent).toBe('b');
  expect(onSelect).not.toHaveBeenCalled();
  fireEvent.keyDown(document.activeElement!, { key: 'Enter' });
  expect(onSelect.mock.calls).toEqual([['b']]);
});
