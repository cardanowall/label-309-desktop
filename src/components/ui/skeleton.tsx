import { type ReactElement } from 'react';

import { cn } from '../../lib/cn';

// The place of something that is on its way. It appears after a moment, since most of
// what the window shows comes from this device and is there at once.
export function Skeleton({ className }: { readonly className?: string }): ReactElement {
  return (
    <div aria-hidden="true" className={cn('cw-skeleton rounded bg-foreground/8', className)} />
  );
}
