// What the app keeps on this device: a backup of what is the user's, and what it can do
// without.

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { SettingRow, SettingRows } from './rows';
import { SaveBackup } from '../backup/save-backup';
import { useChooseBackup } from '../backup/use-choose-backup';
import { Button } from '../ui/button';
import { commands } from '../../bindings';
import { useOutcome } from '../../hooks/use-outcome';
import { formatBytes } from '../../lib/format-bytes';
import { isOk, settled } from '../../lib/ipc';

const SIZE_KEY = ['cache-size'] as const;

export function DataSettings(): ReactElement {
  const t = useTranslations('backup');
  const restore = useChooseBackup();
  return (
    <SettingRows>
      <SettingRow label={t('saveLabel')} hint={t('saveHint')} testId="settings-backup">
        <SaveBackup />
      </SettingRow>
      <SettingRow label={t('restoreLabel')} hint={t('restoreHint')} testId="settings-restore">
        <Button variant="outline" size="sm" onClick={restore} data-testid="backup-restore-open">
          {t('restoreAction')}
        </Button>
      </SettingRow>
      <DownloadedRow />
    </SettingRows>
  );
}

// The files of the records that were opened, still encrypted. They can be downloaded
// again, so nobody is asked twice before they are deleted.
function DownloadedRow(): ReactElement {
  const t = useTranslations('settings');
  const locale = useLocale();
  const queryClient = useQueryClient();
  const say = useOutcome();
  const { data: size = null } = useQuery({
    queryKey: SIZE_KEY,
    // Files come and go on the other screens.
    gcTime: 0,
    queryFn: async () => {
      const result = await commands.getCacheSize();
      return isOk(result) ? result.data : null;
    },
  });
  const { mutate: remove, isPending: isRemoving } = useMutation({
    mutationFn: async () => {
      await say(settled(commands.clearCache()).then(isOk), { text: t('downloadedDeleted') });
      // Some of them may be left when it failed.
      await queryClient.invalidateQueries({ queryKey: SIZE_KEY });
    },
  });
  return (
    <SettingRow
      label={t('downloadedLabel')}
      hint={t('downloadedHint')}
      testId="settings-downloaded"
    >
      {size === null ? null : (
        <span className="text-sm tabular-nums text-foreground" data-testid="settings-cache-size">
          {formatBytes(size, locale)}
        </span>
      )}
      <Button
        variant="outline"
        size="sm"
        onClick={() => remove()}
        disabled={isRemoving || size === '0'}
        data-testid="settings-cache-clear"
      >
        {t('downloadedDelete')}
      </Button>
    </SettingRow>
  );
}
