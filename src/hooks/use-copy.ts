// Copying to the clipboard, and whether something has just been copied. When the system does
// not let the page copy, the user is told so: the value stays on the screen, to be copied by
// hand.

import { useCallback, useEffect, useState } from 'react';
import { useTranslations } from 'use-intl';

import { useOutcome } from './use-outcome';

const SHOWN_FOR_MS = 1500;

async function copiedByPage(value: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    return false;
  }
}

export function useCopy({
  copyBy = copiedByPage,
  onCopied,
  problem,
}: {
  // What copies it, and says whether it did.
  readonly copyBy?: (value: string) => Promise<boolean>;
  readonly onCopied?: (() => void) | undefined;
  // What to say when it could not be copied, if there is more to say than that.
  readonly problem?: string;
} = {}): {
  readonly isCopied: boolean;
  readonly copy: (value: string) => void;
} {
  const t = useTranslations('chrome');
  const say = useOutcome();
  // How many times it was copied, as long as the last time is to be shown.
  const [recent, setRecent] = useState(0);

  useEffect(() => {
    if (recent === 0) return;
    const timer = setTimeout(() => setRecent(0), SHOWN_FOR_MS);
    return () => clearTimeout(timer);
  }, [recent]);

  const copy = useCallback(
    (value: string): void => {
      const work = copyBy(value).then((isDone) => {
        if (isDone) {
          setRecent((count) => count + 1);
          onCopied?.();
        }
        return isDone;
      });
      void say(work, undefined, problem ?? t('copyFailed'));
    },
    [copyBy, onCopied, problem, say, t],
  );

  return { isCopied: recent > 0, copy };
}
