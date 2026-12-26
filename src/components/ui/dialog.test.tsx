// @vitest-environment jsdom

// Where the focus goes when a dialog closes. Most dialogs are opened by something that is
// not a trigger of theirs.

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useEffect, useState, type ReactElement } from 'react';
import { afterEach, expect, it } from 'vitest';

import '../../test-support/jsdom-polyfills';

import { Dialog, DialogPanel, DialogTitle } from './dialog';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from './dropdown-menu';

// Takes the focus when it comes, as a screen does.
function Arriving(): ReactElement {
  useEffect(() => screen.getByTestId('arrived').focus(), []);
  return <button data-testid="arrived">arrived</button>;
}

function Page({ next }: { readonly next?: string }): ReactElement {
  const [isOpen, setIsOpen] = useState(false);
  const [isThere, setIsThere] = useState(true);
  const [hasArrived, setHasArrived] = useState(false);
  return (
    <main id="main-content" tabIndex={-1}>
      {isThere ? <button onClick={() => setIsOpen(true)}>opener</button> : null}
      <DropdownMenu>
        <DropdownMenuTrigger>menu</DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem onSelect={() => setIsOpen(true)}>item</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {hasArrived ? <Arriving /> : null}
      <Dialog open={isOpen} onOpenChange={setIsOpen}>
        <DialogPanel aria-describedby={undefined}>
          <DialogTitle>title</DialogTitle>
          <button
            onClick={() => {
              setIsOpen(false);
              if (next === 'remove') setIsThere(false);
              if (next === 'arrive') setHasArrived(true);
            }}
          >
            close
          </button>
        </DialogPanel>
      </Dialog>
    </main>
  );
}

const button = (name: string): HTMLElement => screen.getByRole('button', { name });
const hasFocus = (element: HTMLElement): Promise<void> =>
  waitFor(() => expect(document.activeElement).toBe(element));

async function openAndClose(): Promise<void> {
  button('opener').focus();
  fireEvent.click(button('opener'));
  await hasFocus(button('close'));
  fireEvent.click(button('close'));
}

afterEach(cleanup);

it('is back where it was', async () => {
  render(<Page />);
  await openAndClose();
  await hasFocus(button('opener'));
});

it('is on the button of the menu that opened the dialog', async () => {
  render(<Page />);
  button('menu').focus();
  fireEvent.keyDown(button('menu'), { key: 'Enter' });
  fireEvent.click(await screen.findByRole('menuitem'));
  await hasFocus(button('close'));
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await hasFocus(button('menu'));
});

it('is in the content when what had it is gone', async () => {
  render(<Page next="remove" />);
  await openAndClose();
  await hasFocus(screen.getByRole('main'));
});

it('stays where the screen put it that came when the dialog closed', async () => {
  render(<Page next="arrive" />);
  await openAndClose();
  await new Promise((done) => setTimeout(done, 5));
  expect(document.activeElement).toBe(screen.getByTestId('arrived'));
});

it('goes on in the dialog that another one was opened over', async () => {
  let openOver: () => void = () => {};
  function Two(): ReactElement {
    const [isOver, setIsOver] = useState(false);
    openOver = () => setIsOver(true);
    return (
      <>
        <button>below</button>
        <Dialog open>
          <DialogPanel aria-describedby={undefined}>
            <DialogTitle>under</DialogTitle>
            <button>first</button>
            <button>second</button>
          </DialogPanel>
        </Dialog>
        <Dialog open={isOver} onOpenChange={setIsOver}>
          <DialogPanel aria-describedby={undefined}>
            <DialogTitle>over</DialogTitle>
            <button autoFocus>field</button>
          </DialogPanel>
        </Dialog>
      </>
    );
  }
  render(<Two />);
  await hasFocus(button('first'));
  button('second').focus();
  act(() => openOver());
  await hasFocus(button('field'));
  fireEvent.keyDown(document.activeElement!, { key: 'Escape' });
  await waitFor(() => expect(screen.queryByRole('button', { name: 'field' })).toBeNull());
  await hasFocus(button('second'));
});
