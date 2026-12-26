// The way to restore a backup, for whatever button begins it: the user chooses the file, and
// the window for the rest opens by itself.

import { useCallback } from 'react';
import { useTranslations } from 'use-intl';

import { useRestoreStore } from '../../stores/restore-store';
import { useToastStore } from '../../stores/toast-store';

export function useChooseBackup(): () => void {
  const t = useTranslations('backup');
  const tChrome = useTranslations('chrome');
  const choose = useRestoreStore((s) => s.choose);
  const say = useToastStore((s) => s.say);
  return useCallback(() => {
    void choose().then((problem) => {
      if (problem === null) return;
      const text = problem === 'file-unavailable' ? t('badName') : tChrome('actionFailed');
      say({ tone: 'problem', text });
    });
  }, [choose, say, t, tChrome]);
}
