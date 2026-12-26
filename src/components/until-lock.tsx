// What is inside begins anew after every lock, so nothing that was typed, shown or open
// before it is there after it. That an open vault takes such parts away while it is locked
// is not enough: a lock and the next unlock may be seen as one change.

import { Fragment, type ReactElement, type ReactNode } from 'react';

import { useLockStore } from '../stores/lock-store';

export function UntilLock({ children }: { readonly children: ReactNode }): ReactElement {
  const locks = useLockStore((s) => s.locks);
  return <Fragment key={locks}>{children}</Fragment>;
}
