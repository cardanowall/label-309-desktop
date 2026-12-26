// Active-route store. Client-side navigation only — selecting a folder swaps
// the in-memory active route, never the document location. The renderer's
// navigation guard blocks real browser navigation, so this store IS the router:
// it holds which surface the content frame shows.

import { create } from 'zustand';

import { DEFAULT_ROUTE, type Route, type SettingsSection } from '../routes';

// What a screen that is gone to does with the focus:
//   - 'heading' moves it to the name of the screen, which announces it and starts the Tab
//     order at its content.
//   - 'suppress' leaves it, for whoever sends the user there puts it somewhere else.
export type RouteFocusIntent = 'heading' | 'suppress';

interface RouteState {
  route: Route;
  // Counts how often the user was taken to a screen, be it the one they were on. Whoever
  // is to take them somewhere after waiting for something sees by it that they have gone on.
  visits: number;
  // Whether the screen just gone to still has to take the focus.
  announces: boolean;
  // Whether the field that searches the list of the screen is to take the focus. It
  // stays so until there is one, for the screen may only be opening.
  wantsSearch: boolean;
  // The part of the settings that is open when they are.
  settingsSection: SettingsSection;
  navigate: (route: Route, opts?: { readonly focus?: RouteFocusIntent }) => void;
  openSettings: (section: SettingsSection) => void;
  // The screen is there. Says, once, whether it is to take the focus.
  arrive: () => boolean;
  // Search the list of this screen, or, where there is none, the records of Explorer.
  focusSearch: () => void;
  // The field has the focus.
  searchFound: () => void;
}

// The screens with a list that can be searched.
const SEARCHED: ReadonlySet<Route> = new Set(['inbox', 'sent', 'explorer', 'contacts']);

export const useRouteStore = create<RouteState>((set, get) => ({
  route: DEFAULT_ROUTE,
  visits: 0,
  // The app does not take the focus when it opens.
  announces: false,
  wantsSearch: false,
  settingsSection: 'general',
  navigate: (route: Route, opts?: { readonly focus?: RouteFocusIntent }) =>
    set((state) => ({
      route,
      visits: state.visits + 1,
      announces: route !== state.route && opts?.focus !== 'suppress',
    })),
  openSettings: (section) => {
    set({ settingsSection: section });
    get().navigate('settings');
  },
  arrive: () => {
    const { announces } = get();
    if (announces) set({ announces: false });
    return announces;
  },
  focusSearch: () =>
    set(({ route, visits }) => ({
      route: SEARCHED.has(route) ? route : 'explorer',
      visits: visits + 1,
      announces: false,
      wantsSearch: true,
    })),
  searchFound: () => set({ wantsSearch: false }),
}));
