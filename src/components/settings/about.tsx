// Which version of the app this is, how it comes to be replaced by a newer one, and whose
// work is in it.

import { useMutation, useQuery } from '@tanstack/react-query';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { LicensesRow } from './licenses';
import { SettingRow, SettingRows } from './rows';
import { NewVersionAction, useNewVersionText } from '../new-version';
import { SegmentedControl, SegmentedControlItem } from '../ui/segmented-control';
import { Switch } from '../ui/switch';
import { commands } from '../../bindings';
import type { UpdateChannel, UpdateStatus_Serialize } from '../../bindings';
import { useOutcome } from '../../hooks/use-outcome';
import { isOk, settled } from '../../lib/ipc';
import { useUpdateStore } from '../../stores/update-store';

const CHANNELS = ['stable', 'beta'] as const satisfies readonly UpdateChannel[];

export function AboutSettings(): ReactElement {
  const t = useTranslations('settings');
  const updates = useUpdateStore((s) => s.status);
  const { data: version = null } = useQuery({
    queryKey: ['app-version'],
    queryFn: async () => {
      const result = await commands.appVersion();
      return isOk(result) ? result.data : null;
    },
  });
  return (
    <>
      <SettingRows>
        <SettingRow label={t('versionLabel')} testId="settings-version">
          <span className="font-mono text-sm text-foreground select-text">{version}</span>
        </SettingRow>
        {updates === null ? null : <NewVersionRow status={updates} />}
      </SettingRows>
      {updates?.replaces_itself ? <UpdateChoices status={updates} /> : null}
      <SettingRows>
        <LicensesRow />
      </SettingRows>
    </>
  );
}

function NewVersionRow({ status }: { readonly status: UpdateStatus_Serialize }): ReactElement {
  const t = useTranslations('updates');
  const text = useNewVersionText(status);
  return (
    <SettingRow
      label={t('label')}
      hint={text}
      isLive
      testId="settings-updates"
      data={{ 'data-stage': status.stage.kind, 'data-problem': status.problem ?? 'none' }}
    >
      <NewVersionAction status={status} />
    </SettingRow>
  );
}

function UpdateChoices({ status }: { readonly status: UpdateStatus_Serialize }): ReactElement {
  const t = useTranslations('updates');
  const say = useOutcome();
  // Each choice is shown at once, so that the next click is about what is on the screen. The
  // core tells what is chosen by the time it is kept, so one that was not is not shown on.
  // One at a time, so that the last choice is the one kept.
  const scope = { id: 'updates' };
  const automatic = useMutation({
    scope,
    mutationFn: (chosen: boolean) =>
      say(settled(commands.setUpdatesAutomatically(chosen)).then(isOk)),
  });
  const channel = useMutation({
    scope,
    mutationFn: (chosen: UpdateChannel) =>
      say(settled(commands.setUpdateChannel(chosen)).then(isOk)),
  });
  return (
    <SettingRows>
      <SettingRow
        label={t('automaticLabel')}
        hint={t('automaticHint')}
        testId="settings-updates-automatic"
      >
        <Switch
          checked={automatic.isPending ? automatic.variables : status.automatic}
          onCheckedChange={(checked) => automatic.mutate(checked)}
          aria-label={t('automaticLabel')}
          data-testid="settings-updates-automatic-control"
        />
      </SettingRow>
      <SettingRow label={t('channelLabel')} hint={t('channelHint')} testId="settings-channel">
        <SegmentedControl
          value={channel.isPending ? channel.variables : status.channel}
          disabled={status.stage.kind === 'installing'}
          onValueChange={(value) => channel.mutate(value as UpdateChannel)}
          aria-label={t('channelLabel')}
          className="w-auto"
        >
          {CHANNELS.map((one) => (
            <SegmentedControlItem key={one} value={one} data-testid={`settings-channel-${one}`}>
              {t(one)}
            </SegmentedControlItem>
          ))}
        </SegmentedControl>
      </SettingRow>
    </SettingRows>
  );
}
