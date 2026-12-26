// Whether a component is still on the screen, for what it does after something it has
// waited for. Whoever has left it went on to something else, which is not to be replaced.

import { useEffect, useRef, type RefObject } from 'react';

export function useIsShown(): RefObject<boolean> {
  const isShown = useRef(false);
  useEffect(() => {
    isShown.current = true;
    return () => {
      isShown.current = false;
    };
  }, []);
  return isShown;
}
