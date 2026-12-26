// Choosing how the app looks, from the settings, the palette or the menu. It is shown at
// once. If it could not be kept, the user is told that it ends with the app.

import { useCallback } from 'react';
import { useTranslations } from 'use-intl';

import type { Theme } from '../bindings';
import { useThemeStore } from '../stores/theme-store';
import { useOutcome } from './use-outcome';

export function useChooseTheme(): (theme: Theme) => void {
  const t = useTranslations('settings');
  const say = useOutcome();
  return useCallback(
    (theme) => void say(useThemeStore.getState().setTheme(theme), undefined, t('themeNotKept')),
    [say, t],
  );
}
