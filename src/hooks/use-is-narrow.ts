// Whether the window has less room than `width` pixels. It cannot be made that small, but the
// larger text one can set in Windows and Linux enlarges everything in it, and so there is
// room for less.

import { useCallback, useSyncExternalStore } from 'react';

export function useIsNarrow(width: number): boolean {
  const query = `(width < ${width}px)`;
  const follow = useCallback(
    (onChange: () => void) => {
      const media = window.matchMedia?.(query);
      media?.addEventListener('change', onChange);
      return () => media?.removeEventListener('change', onChange);
    },
    [query],
  );
  return useSyncExternalStore(follow, () => window.matchMedia?.(query).matches ?? false);
}
