// @vitest-environment jsdom

// The shared listbox keyboard model. These pin the mail-client key behaviours the
// three list panes rely on: arrows + j/k move selection (and roving focus),
// Home/End jump, Enter opens the row that has the focus, Delete/Backspace dismiss (only when provided),
// Escape closes, clamping at the ends (no wrap), and a modified chord is ignored
// so global ⌘/Ctrl accelerators pass through. Assertions are on the callbacks and
// the roving-tabindex / aria-selected DOM state — never on markup strings.

import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState, type ReactElement } from 'react';
import { createPortal } from 'react-dom';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { useListboxNavigation } from './use-listbox-navigation';

interface Spies {
  readonly onSelect?: (id: string) => void;
  readonly onDismiss?: (id: string) => void;
  readonly onClose?: () => void;
}

const IDS = ['a', 'b', 'c'];

function Harness({
  ids = IDS,
  initialSelected = null,
  spies = {},
  withDismiss = true,
  withClose = true,
  withMenu = false,
  opensOnTheWay = true,
}: {
  readonly ids?: readonly string[];
  readonly initialSelected?: string | null;
  readonly spies?: Spies;
  readonly withDismiss?: boolean;
  readonly withClose?: boolean;
  readonly withMenu?: boolean;
  readonly opensOnTheWay?: boolean;
}): ReactElement {
  const [selected, setSelected] = useState<string | null>(initialSelected);
  const nav = useListboxNavigation({
    itemIds: ids,
    selectedId: selected,
    onSelect: (id) => {
      spies.onSelect?.(id);
      setSelected(id);
    },
    opensOnTheWay,
    focus: (id) => screen.getByTestId(`opt-${id}`).focus(),
    onDismiss: withDismiss ? spies.onDismiss : undefined,
    onClose: withClose ? spies.onClose : undefined,
  });
  return (
    <ul data-testid="listbox" {...nav.containerProps}>
      {ids.map((id) => (
        <li key={id} data-testid={`opt-${id}`} {...nav.optionProps(id)}>
          {id}
        </li>
      ))}
      {withMenu ? createPortal(<div data-testid="menu" />, document.body) : null}
    </ul>
  );
}

function press(key: string, init: Record<string, unknown> = {}): void {
  fireEvent.keyDown(screen.getByTestId('listbox'), { key, ...init });
}

function selectedId(): string | null {
  const opt = IDS.map((id) => screen.getByTestId(`opt-${id}`)).find(
    (el) => el.getAttribute('aria-selected') === 'true',
  );
  return opt?.textContent ?? null;
}

afterEach(cleanup);

describe('useListboxNavigation', () => {
  it('ArrowDown / j move selection forward and ArrowUp / k backward', () => {
    const onSelect = vi.fn();
    render(<Harness spies={{ onSelect }} />);

    press('ArrowDown'); // none → first
    expect(onSelect).toHaveBeenLastCalledWith('a');
    press('ArrowDown'); // a → b
    expect(onSelect).toHaveBeenLastCalledWith('b');
    press('j'); // b → c
    expect(onSelect).toHaveBeenLastCalledWith('c');
    press('k'); // c → b
    expect(onSelect).toHaveBeenLastCalledWith('b');
    press('ArrowUp'); // b → a
    expect(onSelect).toHaveBeenLastCalledWith('a');
  });

  it('Home / End jump to the first / last row', () => {
    render(<Harness initialSelected="b" />);
    press('End');
    expect(selectedId()).toBe('c');
    press('Home');
    expect(selectedId()).toBe('a');
  });

  it('clamps at the ends (no wrap)', () => {
    const onSelect = vi.fn();
    render(<Harness initialSelected="a" spies={{ onSelect }} />);
    press('ArrowUp'); // already first → stays a
    expect(selectedId()).toBe('a');

    cleanup();
    render(<Harness initialSelected="c" spies={{ onSelect }} />);
    press('ArrowDown'); // already last → stays c
    expect(selectedId()).toBe('c');
  });

  it('opens nothing on the way where a row takes the place of the list', () => {
    render(<Harness opensOnTheWay={false} />);
    const go = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
    screen.getByTestId('listbox').focus();
    for (const key of ['ArrowDown', 'j', 'End', 'ArrowUp']) go(key);
    expect(document.activeElement).toBe(screen.getByTestId('opt-b'));
    expect(selectedId()).toBeNull();
    go('Enter');
    expect(selectedId()).toBe('b');
  });

  it('Enter opens the row that has the focus, which need not be the open one', () => {
    render(<Harness initialSelected="a" />);
    screen.getByTestId('opt-c').focus();
    fireEvent.keyDown(document.activeElement!, { key: 'Enter' });
    expect(selectedId()).toBe('c');
  });

  it('Delete / Backspace dismiss only when onDismiss is provided', () => {
    const onDismiss = vi.fn();
    const { unmount } = render(<Harness initialSelected="b" spies={{ onDismiss }} withDismiss />);
    press('Delete');
    expect(onDismiss).toHaveBeenCalledWith('b');
    press('Backspace');
    expect(onDismiss).toHaveBeenCalledTimes(2);
    unmount();

    // Without an onDismiss the key is a no-op.
    const noop = vi.fn();
    render(<Harness initialSelected="b" spies={{ onDismiss: noop }} withDismiss={false} />);
    press('Delete');
    expect(noop).not.toHaveBeenCalled();
  });

  it('Escape calls onClose', () => {
    const onClose = vi.fn();
    render(<Harness initialSelected="b" spies={{ onClose }} />);
    press('Escape');
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('ignores a modified chord so global accelerators pass through', () => {
    const onSelect = vi.fn();
    render(<Harness spies={{ onSelect }} />);
    press('ArrowDown', { metaKey: true });
    press('ArrowDown', { ctrlKey: true });
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('exposes a roving tabindex + aria-selected: only the selected option is tabbable', () => {
    render(<Harness initialSelected="b" />);
    expect(screen.getByTestId('opt-a').getAttribute('tabindex')).toBe('-1');
    expect(screen.getByTestId('opt-b').getAttribute('tabindex')).toBe('0');
    expect(screen.getByTestId('opt-b').getAttribute('aria-selected')).toBe('true');
    expect(screen.getByTestId('opt-a').getAttribute('aria-selected')).toBe('false');
    // The container carries the listbox role and leaves the tab order once a row
    // is selected (the roving option carries focus instead).
    expect(screen.getByTestId('listbox').getAttribute('role')).toBe('listbox');
    expect(screen.getByTestId('listbox').getAttribute('tabindex')).toBe('-1');
  });

  it('is focusable at the container while nothing is selected', () => {
    render(<Harness initialSelected={null} />);
    expect(screen.getByTestId('listbox').getAttribute('tabindex')).toBe('0');
  });

  it('stays valid and focusable when the selection is no longer in the list (dismissed row)', () => {
    // `selectedId` points at a row that has left the scope (a dismiss/restore
    // reconciled asynchronously). The listbox must not become a focus black hole:
    // the container stays tabbable, NO option is tabbable, and no
    // aria-activedescendant dangles at the removed node.
    render(<Harness initialSelected="gone" />);
    const listbox = screen.getByTestId('listbox');
    expect(listbox.getAttribute('tabindex')).toBe('0');
    expect(listbox.getAttribute('aria-activedescendant')).toBeNull();
    for (const id of IDS) {
      const opt = screen.getByTestId(`opt-${id}`);
      expect(opt.getAttribute('tabindex')).toBe('-1');
      expect(opt.getAttribute('aria-selected')).toBe('false');
    }
  });

  it('leaves alone a key pressed in what a row has opened elsewhere on the page', () => {
    // React brings the events of a menu to the row it belongs to, wherever it is drawn.
    const onSelect = vi.fn();
    const onDismiss = vi.fn();
    render(<Harness initialSelected="b" spies={{ onSelect, onDismiss }} withMenu />);
    for (const key of ['ArrowDown', 'Enter', 'Delete']) {
      fireEvent.keyDown(screen.getByTestId('menu'), { key });
    }
    expect(onSelect).not.toHaveBeenCalled();
    expect(onDismiss).not.toHaveBeenCalled();
  });
});
