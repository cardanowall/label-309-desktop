// Saving an open file. How it went is said beside the file. When that was closed meanwhile,
// by a lock of the vault or by the user, it is said over whatever screen they are on.

import { useMemo } from 'react';
import { useTranslations } from 'use-intl';

import { useOpenedStore, type OpenCommand, type SaveOutcome } from '../stores/opened-store';
import { useToastStore } from '../stores/toast-store';

export function useSaveOpened(): {
  readonly save: (address: string, command: OpenCommand) => void;
  // The file that was opened last.
  readonly saveLatest: () => void;
} {
  const t = useTranslations('openedFile');
  const say = useToastStore((s) => s.say);
  return useMemo(() => {
    const told = async (saving: Promise<SaveOutcome | null>): Promise<void> => {
      const outcome = await saving;
      if (outcome?.kind === 'saved') {
        say({ tone: 'done', text: t('savedAs', { name: outcome.fileName }) });
      } else if (outcome?.kind === 'failed') {
        say({ tone: 'problem', text: t('notSaved') });
      }
    };
    const { save, saveLatest } = useOpenedStore.getState();
    return {
      save: (address, command) => void told(save(address, command)),
      saveLatest: () => void told(saveLatest()),
    };
  }, [say, t]);
}
