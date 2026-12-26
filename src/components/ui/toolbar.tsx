import { type ReactElement, type ReactNode } from 'react';

import { cn } from '../../lib/cn';
import { IS_MAC } from '../../lib/platform';

// Makes an element a place to move the window by, with everything in it that is no
// control. Only where the window has no title bar of its own.
export const DRAGS_WINDOW = IS_MAC ? { 'data-tauri-drag-region': 'deep' } : {};

// The bar over a pane. All of them have one height, so they line up into the bar of the
// window.
export function Toolbar({
  className,
  children,
}: {
  readonly className?: string;
  readonly children?: ReactNode;
}): ReactElement {
  return (
    <header
      {...DRAGS_WINDOW}
      className={cn('flex h-13 shrink-0 items-center gap-2 border-b border-border px-4', className)}
    >
      {children}
    </header>
  );
}
