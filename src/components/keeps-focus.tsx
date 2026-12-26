// A place that keeps the keyboard. A button that goes away when it is pressed, like the
// one that removes its row, takes the focus with it, and the next Tab would begin at the
// top of the window. Here the focus goes on to what has come in its place.

import { useEffect, useRef, type ReactElement, type ReactNode } from 'react';

import { cn } from '../lib/cn';

const CONTROLS = 'button:not(:disabled), input:not(:disabled), textarea:not(:disabled)';

export function KeepsFocus({
  className,
  children,
}: {
  readonly className?: string;
  readonly children: ReactNode;
}): ReactElement {
  const place = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = place.current;
    if (root === null) return;
    const controls = (): HTMLElement[] => [...root.querySelectorAll<HTMLElement>(CONTROLS)];
    // The control in here that had the focus last, and which of them it was.
    let held: { readonly control: HTMLElement; readonly index: number } | null = null;
    const onFocusIn = ({ target }: FocusEvent): void => {
      held =
        target instanceof HTMLElement
          ? { control: target, index: controls().indexOf(target) }
          : null;
    };
    const onFocusOut = ({ relatedTarget }: FocusEvent): void => {
      if (relatedTarget !== null) held = null;
    };
    const changes = new MutationObserver(() => {
      if (held === null) return;
      if (root.contains(held.control)) {
        held = { ...held, index: controls().indexOf(held.control) };
        return;
      }
      const { index } = held;
      held = null;
      if (document.activeElement !== document.body) return;
      const left = controls();
      (left[Math.min(index, left.length - 1)] ?? root).focus();
    });
    root.addEventListener('focusin', onFocusIn);
    root.addEventListener('focusout', onFocusOut);
    changes.observe(root, { childList: true, subtree: true });
    return () => {
      root.removeEventListener('focusin', onFocusIn);
      root.removeEventListener('focusout', onFocusOut);
      changes.disconnect();
    };
  }, []);
  return (
    <div ref={place} tabIndex={-1} className={cn('outline-none', className)}>
      {children}
    </div>
  );
}
