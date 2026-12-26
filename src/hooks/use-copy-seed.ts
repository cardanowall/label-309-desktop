// Copying a seed. The core does it, not the page: only there can it be marked as a secret,
// which is to get into no history of the clipboard and to no other device.

import { useCallback, useEffect, useRef, type RefObject } from 'react';
import { useTranslations } from 'use-intl';

import { useCopy } from './use-copy';
import { commands } from '../bindings';
import { isOk, settled } from '../lib/ipc';

const copiedByCore = (seed: string): Promise<boolean> =>
  settled(commands.copySeed(seed)).then(isOk);

// Whatever is copied or cut on the page and has in it what `holder` has: `instead` is done, and
// the page puts nothing on the clipboard.
export function useCopiesOf(holder: RefObject<HTMLElement | null>, instead: () => void): void {
  useEffect(() => {
    const onCopy = (event: ClipboardEvent): void => {
      const it = holder.current;
      if (it === null) return;
      // What is selected in a field is only known to the field. Outside of one it may begin
      // anywhere on the page, so it is not enough to ask the element.
      const selected = document.getSelection();
      const isAround =
        selected !== null && selected.rangeCount > 0 && selected.getRangeAt(0).intersectsNode(it);
      if (event.target !== it && !isAround) return;
      event.preventDefault();
      event.stopPropagation();
      instead();
    };
    const options = { capture: true };
    document.addEventListener('copy', onCopy, options);
    document.addEventListener('cut', onCopy, options);
    return () => {
      document.removeEventListener('copy', onCopy, options);
      document.removeEventListener('cut', onCopy, options);
    };
  }, [holder, instead]);
}

export function useCopySeed<Shown extends HTMLElement>(
  seed: string,
): {
  readonly isCopied: boolean;
  readonly copy: () => void;
  // The element that shows the seed. Whatever is copied with the keyboard and has it in it
  // is copied like this too.
  readonly shown: RefObject<Shown | null>;
} {
  const t = useTranslations('identity');
  const { isCopied, copy: copyIt } = useCopy({
    copyBy: copiedByCore,
    problem: t('seedNotCopied'),
  });
  const copy = useCallback((): void => copyIt(seed), [copyIt, seed]);

  const shown = useRef<Shown>(null);
  useCopiesOf(shown, copy);

  return { isCopied, copy, shown };
}
