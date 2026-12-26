// How the app looks, what language it speaks, and what it says while it is out of sight.

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { SettingRow, SettingRows } from './rows';
import { SegmentedControl, SegmentedControlItem } from '../ui/segmented-control';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '../ui/select';
import { commands } from '../../bindings';
import type { LocalePreference, NotificationTier, Theme } from '../../bindings';
import { useChooseTheme } from '../../hooks/use-choose-theme';
import { useOutcome } from '../../hooks/use-outcome';
import { isOk, settled } from '../../lib/ipc';
import { useLocaleStore } from '../../stores/locale-store';
import { useThemeStore } from '../../stores/theme-store';

const THEMES = [
  { value: 'light', label: 'themeLight' },
  { value: 'dark', label: 'themeDark' },
  { value: 'system', label: 'themeSystem' },
] as const satisfies ReadonlyArray<{ value: Theme; label: string }>;

// Every language is called what those who speak it call it, so that they find it.
const LANGUAGES: ReadonlyArray<{
  readonly value: Exclude<LocalePreference, 'system'>;
  readonly name: string;
}> = [
  { value: 'en', name: 'English' },
  { value: 'de', name: 'Deutsch' },
  { value: 'es', name: 'Español' },
  { value: 'fr', name: 'Français' },
  { value: 'it', name: 'Italiano' },
  { value: 'pt', name: 'Português' },
  { value: 'ru', name: 'Русский' },
  { value: 'zh', name: '中文' },
  { value: 'ja', name: '日本語' },
  { value: 'ko', name: '한국어' },
];

const TIERS = [
  { value: 'off', label: 'notificationsOff' },
  { value: 'generic', label: 'notificationsGeneric' },
  { value: 'detailed', label: 'notificationsDetailed' },
] as const satisfies ReadonlyArray<{ value: NotificationTier; label: string }>;

const TIER_KEY = ['notification-tier'] as const;

// The core shows the notifications, so it keeps this too.
function useNotificationTier(): {
  // Null until it was read.
  readonly tier: NotificationTier | null;
  readonly choose: (tier: NotificationTier) => void;
} {
  const queryClient = useQueryClient();
  const say = useOutcome();
  const { data: tier = null } = useQuery({
    queryKey: TIER_KEY,
    queryFn: async () => {
      const result = await commands.getNotificationTier();
      return isOk(result) ? result.data : null;
    },
  });
  const { mutate } = useMutation({
    mutationKey: TIER_KEY,
    // One at a time, so that the last choice is the one kept.
    scope: { id: 'notification-tier' },
    onMutate: (next: NotificationTier) => queryClient.setQueryData(TIER_KEY, next),
    mutationFn: async (next: NotificationTier) => {
      const saving = settled(commands.setNotificationTier(next)).then(isOk);
      await say(saving);
      // The choice is shown as made at once; here it was not. One that was made after it
      // is still to be saved, and stays shown.
      if (!(await saving) && queryClient.isMutating({ mutationKey: TIER_KEY }) === 1) {
        await queryClient.invalidateQueries({ queryKey: TIER_KEY });
      }
    },
  });
  return { tier, choose: mutate };
}

export function GeneralSettings(): ReactElement {
  const t = useTranslations('settings');
  const theme = useThemeStore((s) => s.theme);
  const isThemeKnown = useThemeStore((s) => s.hydrated);
  const chooseTheme = useChooseTheme();
  const locale = useLocaleStore((s) => s.preference);
  const setLocale = useLocaleStore((s) => s.setLocale);
  const { tier, choose } = useNotificationTier();
  const say = useOutcome();

  // Nothing is shown as chosen before it is known what is.
  return (
    <>
      <SettingRows>
        <SettingRow label={t('themeLabel')} testId="settings-theme">
          <SegmentedControl
            value={isThemeKnown ? theme : ''}
            onValueChange={(value) => chooseTheme(value as Theme)}
            aria-label={t('themeLabel')}
            className="w-auto"
          >
            {THEMES.map(({ value, label }) => (
              <SegmentedControlItem
                key={value}
                value={value}
                data-testid={`settings-theme-${value}`}
              >
                {t(label)}
              </SegmentedControlItem>
            ))}
          </SegmentedControl>
        </SettingRow>
        <SettingRow label={t('localeLabel')} testId="settings-language">
          <Select
            value={locale}
            onValueChange={(value) => void say(setLocale(value as LocalePreference))}
          >
            <SelectTrigger
              className="w-52"
              aria-label={t('localeLabel')}
              data-testid="settings-locale-control"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="system" data-testid="settings-locale-system">
                {t('localeSystem')}
              </SelectItem>
              {LANGUAGES.map(({ value, name }) => (
                <SelectItem key={value} value={value} data-testid={`settings-locale-${value}`}>
                  {name}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </SettingRow>
      </SettingRows>
      {tier === null ? null : (
        <SettingRows>
          <SettingRow
            label={t('notificationsLabel')}
            hint={t('notificationsHint')}
            testId="settings-notifications"
          >
            <Select value={tier} onValueChange={(value) => choose(value as NotificationTier)}>
              <SelectTrigger
                className="w-52"
                aria-label={t('notificationsLabel')}
                data-testid="settings-notifications-control"
                data-value={tier}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {TIERS.map(({ value, label }) => (
                  <SelectItem
                    key={value}
                    value={value}
                    data-testid={`settings-notifications-${value}`}
                  >
                    {t(label)}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </SettingRow>
        </SettingRows>
      )}
    </>
  );
}
