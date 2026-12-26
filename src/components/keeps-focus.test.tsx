// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState, type ReactElement } from 'react';
import { afterEach, expect, it } from 'vitest';

import { KeepsFocus } from './keeps-focus';

function Rows(): ReactElement {
  const [rows, setRows] = useState(['a', 'b', 'c']);
  return (
    <>
      <KeepsFocus>
        {rows.map((row) => (
          <button key={row} type="button" onClick={() => setRows(rows.filter((r) => r !== row))}>
            {row}
          </button>
        ))}
        <p>rows</p>
      </KeepsFocus>
      <button type="button" onClick={() => setRows(['c'])}>
        outside
      </button>
    </>
  );
}

const button = (name: string): HTMLElement => screen.getByRole('button', { name });
const press = async (name: string): Promise<void> => {
  button(name).focus();
  fireEvent.click(button(name));
  // The change is seen after it was made.
  await new Promise((resolve) => setTimeout(resolve));
};

afterEach(cleanup);

it('hands the focus to what comes in the place of a button that is gone', async () => {
  render(<Rows />);
  await press('b');
  expect(document.activeElement).toBe(button('c'));
  // There is none after the last one.
  await press('c');
  expect(document.activeElement).toBe(button('a'));
  // The place itself, when there is none left: the next Tab goes on from there.
  await press('a');
  expect(document.activeElement).toBe(screen.getByText('rows').parentElement);
});

it('takes the focus from nobody', async () => {
  render(<Rows />);
  button('a').focus();
  await press('outside');
  expect(document.activeElement).toBe(button('outside'));
});
