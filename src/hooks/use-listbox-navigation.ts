// The keys of a list of rows: arrows and j/k go from row to row, Home and End to the
// ends, Enter opens a row, Delete takes it out where that is possible, Escape closes what is
// open. The same in every list, as in a mail client.
//
// The row that has the focus really has it, which the webview of macOS reads out more
// reliably than a row that is only pointed at. Tab enters the list at the open row, or at
// the list itself while none is open.
//
// Only keys pressed inside the list get here, and none with Cmd, Ctrl or Alt: those
// belong to the menu of the app.

import { useId, useMemo, type KeyboardEvent } from 'react';

export interface ListboxNavOptions {
  // The rows that were read, in order. End goes to the last of them.
  readonly itemIds: readonly string[];
  // The selected row id, or null when nothing is selected yet.
  readonly selectedId: string | null;
  readonly onSelect: (id: string) => void;
  // Whether a row is opened as soon as the keys get to it, and not only with Enter.
  readonly opensOnTheWay: boolean;
  // Bring a row into sight and give it the focus. It need not be in the page yet.
  readonly focus: (id: string) => void;
  // Delete/Backspace on the current row (Inbox dismiss). Omitted where the
  // surface has no dismiss.
  readonly onDismiss?: (id: string) => void;
  // Escape (Inbox: close an open preview; others: clear selection). Omitted =
  // no-op.
  readonly onClose?: () => void;
}

export interface ListboxOptionProps {
  readonly role: 'option';
  readonly id: string;
  readonly 'aria-selected': boolean;
  readonly tabIndex: number;
}

export interface ListboxContainerProps {
  readonly role: 'listbox';
  readonly id: string;
  readonly tabIndex: number;
  readonly 'aria-activedescendant'?: string;
  readonly onKeyDown: (event: KeyboardEvent<HTMLElement>) => void;
}

export interface ListboxNav {
  readonly containerProps: ListboxContainerProps;
  // Props for the option element representing `id`. Spread onto the row element
  // (its click/selection handler, data-* hooks, and styling stay on the row).
  optionProps: (id: string) => ListboxOptionProps;
}

// Clamp an index into [0, length): no wrap, matching mailbox convention where
// arrowing past the last row stays on the last row.
function clamp(index: number, length: number): number {
  if (index < 0) return 0;
  if (index >= length) return length - 1;
  return index;
}

export function useListboxNavigation(options: ListboxNavOptions): ListboxNav {
  const { itemIds, selectedId, onSelect, opensOnTheWay, focus, onDismiss, onClose } = options;
  // A base id unique to this listbox instance, so option DOM ids never collide
  // across two listboxes on the same screen.
  const baseId = useId();

  return useMemo(() => {
    const listId = `${baseId}-list`;
    const domId = (itemId: string): string => `${baseId}-opt-${itemId}`;

    const goTo = (id: string): void => {
      if (opensOnTheWay) onSelect(id);
      focus(id);
    };

    const onKeyDown = (event: KeyboardEvent<HTMLElement>): void => {
      // Never intercept a modified chord — the native menu owns ⌘/Ctrl accelerators.
      if (event.metaKey || event.ctrlKey || event.altKey) {
        return;
      }
      const targetElement = event.target as HTMLElement | null;
      // React passes on what is pressed in a menu or a dialog that a row has opened, but
      // that is elsewhere on the page, and the keys are its own.
      if (event.defaultPrevented || !event.currentTarget.contains(targetElement)) {
        return;
      }
      // Ignore keys originating in an editable descendant (a future inline input).
      const targetTag = targetElement?.tagName;
      if (targetTag === 'INPUT' || targetTag === 'TEXTAREA' || targetTag === 'SELECT') {
        return;
      }
      if (itemIds.length === 0) {
        return;
      }

      // The keys go on from the row that has the focus, which need not be the selected
      // one: rows that were just added are focused without being opened.
      const focused = targetElement?.closest('[role="option"]')?.id;
      const focusedIndex =
        focused === undefined ? -1 : itemIds.findIndex((itemId) => domId(itemId) === focused);
      const currentIndex =
        focusedIndex !== -1 || selectedId === null ? focusedIndex : itemIds.indexOf(selectedId);
      const currentId = itemIds[currentIndex];

      switch (event.key) {
        case 'ArrowDown':
        case 'j': {
          event.preventDefault();
          const next = currentIndex < 0 ? 0 : clamp(currentIndex + 1, itemIds.length);
          goTo(itemIds[next]!);
          break;
        }
        case 'ArrowUp':
        case 'k': {
          event.preventDefault();
          const prev =
            currentIndex < 0 ? itemIds.length - 1 : clamp(currentIndex - 1, itemIds.length);
          goTo(itemIds[prev]!);
          break;
        }
        case 'Home': {
          event.preventDefault();
          goTo(itemIds[0]!);
          break;
        }
        case 'End': {
          event.preventDefault();
          goTo(itemIds[itemIds.length - 1]!);
          break;
        }
        case 'Enter': {
          // A row that has the focus and is not open, such as one just added.
          if (currentId !== undefined) {
            event.preventDefault();
            onSelect(currentId);
          }
          break;
        }
        case 'Delete':
        case 'Backspace': {
          if (currentId !== undefined && onDismiss) {
            event.preventDefault();
            onDismiss(currentId);
          }
          break;
        }
        case 'Escape': {
          if (onClose) {
            event.preventDefault();
            onClose();
          }
          break;
        }
        default:
          break;
      }
    };

    // The selection only drives roving focus + the active-descendant when it is
    // actually one of the rendered rows. A dismiss/restore can remove the
    // selected row from the scope while `selectedId` still points at it (the
    // surface reconciles asynchronously): treating that stale id as "selected"
    // would leave the container non-tabbable (tabIndex -1) with NO option
    // tabbable AND `aria-activedescendant` pointing at a node that no longer
    // exists — a keyboard focus black hole. Deriving from list membership keeps
    // the listbox reachable: when the selection is not in the list, the container
    // is tabbable and no active-descendant is emitted.
    const selectedInList = selectedId !== null && itemIds.includes(selectedId);

    const containerProps: ListboxContainerProps = {
      role: 'listbox',
      id: listId,
      // Focusable while no rendered row is selected (nothing selected yet, or the
      // selected row just left the list), so the keyboard can always enter the
      // list; once a real row is selected the roving option carries focus.
      tabIndex: selectedInList ? -1 : 0,
      ...(selectedInList ? { 'aria-activedescendant': domId(selectedId!) } : {}),
      onKeyDown,
    };

    const optionProps = (id: string): ListboxOptionProps => ({
      role: 'option',
      id: domId(id),
      'aria-selected': id === selectedId,
      // Only a selected row THAT IS in the list is tabbable; a stale selection
      // leaves every option -1 (and the container tabbable, above).
      tabIndex: selectedInList && id === selectedId ? 0 : -1,
    });

    return { containerProps, optionProps };
  }, [baseId, itemIds, selectedId, onSelect, opensOnTheWay, focus, onDismiss, onClose]);
}
