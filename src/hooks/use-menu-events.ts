// What the menu of the app asks of the window, and what the window tells the menu.
//
// The menu is the core's, and so are all shortcuts of the app: they belong to its items,
// so the window listens to the menu and to no keys. What the core can do itself, such as
// locking the vault, does not come here.

import { useEffect } from 'react';

import { useChooseTheme } from './use-choose-theme';
import { useSaveOpened } from './use-save-opened';
import type { Theme } from '../bindings';
import { commands, events } from '../bindings';
import { isDialogOpen } from '../components/ui/dialog';
import { listening, oneAtATime, settled } from '../lib/ipc';
import { FOLDER_ROUTES, type Route } from '../routes';
import { hasOpenFile, useOpenedStore } from '../stores/opened-store';
import { usePaletteStore } from '../stores/palette-store';
import { useRouteStore } from '../stores/route-store';
import { useThemeStore } from '../stores/theme-store';

const SCREENS: readonly Route[] = [...FOLDER_ROUTES, 'compose'];

const NEXT_THEME: Record<Theme, Theme> = { light: 'dark', dark: 'system', system: 'light' };

// What takes the user somewhere else, or opens something over the screen.
const GOES: Readonly<Record<string, () => void>> = {
  'search.focus': () => useRouteStore.getState().focusSearch(),
  palette: () => usePaletteStore.getState().toggle(),
  // What the core finds out is shown there.
  updates: () => useRouteStore.getState().openSettings('about'),
};

const tell = oneAtATime();

export function useMenuEvents(): void {
  const chooseTheme = useChooseTheme();
  const { saveLatest } = useSaveOpened();

  useEffect(
    () =>
      listening(
        [
          events.menuNavigate.listen(({ payload: { target } }) => {
            if (target === 'theme.toggle') {
              chooseTheme(NEXT_THEME[useThemeStore.getState().theme]);
              return;
            }
            const { isOpen, setOpen } = usePaletteStore.getState();
            // A dialog is answered first: what is typed in it would go with its screen, and an
            // open file is behind it, where the user does not see what becomes of it.
            if (isDialogOpen() && !isOpen) return;
            // What is chosen in the menu is not chosen in the palette.
            if (target !== 'palette') setOpen(false);
            const screen = SCREENS.find((route) => route === target);
            if (screen !== undefined) useRouteStore.getState().navigate(screen);
            else if (target === 'file.save') saveLatest();
            else if (target === 'file.close') useOpenedStore.getState().closeLatest();
            else GOES[target]?.();
          }),
        ],
        () => undefined,
      ),
    [chooseTheme, saveLatest],
  );

  // The menu has what can be done with an open file only while there is one.
  const hasFile = useOpenedStore(hasOpenFile);
  useEffect(() => {
    void tell(() => settled(commands.setHasOpenFile(hasFile)));
  }, [hasFile]);
}
