// Say what came of something the user has done to a row, over whatever screen they are on
// by then, with the way to take it back where there is one.

import { useCallback } from 'react';
import { useTranslations } from 'use-intl';

import { useToastStore } from '../stores/toast-store';

export interface Done {
  readonly text: string;
  // Resolves to whether it was taken back.
  readonly undo?: () => Promise<boolean>;
}

// `work` resolves to whether it was done. Without a `done`, only a failure is said: what
// was done is seen where it was. `problem` says it in other words than that it did not work.
export type SayOutcome = (work: Promise<boolean>, done?: Done, problem?: string) => Promise<void>;

export function useOutcome(): SayOutcome {
  const t = useTranslations('chrome');
  const say = useToastStore((s) => s.say);
  return useCallback(
    async (work, done, problem) => {
      const failed = (): number => say({ tone: 'problem', text: t('actionFailed') });
      if (!(await work)) say({ tone: 'problem', text: problem ?? t('actionFailed') });
      else if (done !== undefined) {
        const { text, undo } = done;
        const takeBack = async (undoing: Promise<boolean>): Promise<void> => {
          if (!(await undoing)) failed();
        };
        say({
          tone: 'done',
          text,
          ...(undo === undefined
            ? {}
            : { action: { label: t('undo'), run: () => void takeBack(undo()) } }),
        });
      }
    },
    [t, say],
  );
}
