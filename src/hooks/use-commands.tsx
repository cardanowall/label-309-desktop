// What the command palette offers: the screens, what the app can do from anywhere, and,
// once something is typed, the identities to publish as and the contacts to write to.

import {
  Contrast,
  Lock,
  LockOpen,
  PlugZap,
  RefreshCw,
  Settings,
  Sun,
  Moon,
  type LucideIcon,
} from 'lucide-react';
import { useMemo, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { Theme } from '../bindings';
import { useChooseTheme } from './use-choose-theme';
import { useNames } from './use-names';
import { Fingerprint } from '../components/fingerprint';
import { shortcutLabel } from '../lib/platform';
import { hasAddress } from '../lib/recipients';
import { FOLDER_ROUTES, ROUTE_META, SETTINGS_SECTIONS } from '../routes';
import { useActiveIdentityStore } from '../stores/active-identity-store';
import { useComposeStore } from '../stores/compose-store';
import { useContactsStore } from '../stores/contacts-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { useSyncStore } from '../stores/sync';
import { askToUnlock } from '../stores/unlock-store';

export type CommandGroup = 'screens' | 'actions' | 'identities' | 'contacts';

export interface Command {
  // No two have the same.
  readonly id: string;
  readonly group: CommandGroup;
  readonly label: string;
  readonly icon: ReactElement;
  readonly shortcut?: string;
  readonly run: () => void;
}

// The windows a command may open.
export interface CommandDialogs {
  readonly addGateway: () => void;
}

const THEMES = [
  { theme: 'light', label: 'themeLight', icon: Sun },
  { theme: 'dark', label: 'themeDark', icon: Moon },
  { theme: 'system', label: 'themeSystem', icon: Contrast },
] as const satisfies readonly { theme: Theme; label: string; icon: LucideIcon }[];

export function useCommands({ addGateway }: CommandDialogs): readonly Command[] {
  const t = useTranslations('palette');
  const tNav = useTranslations('nav');
  const tChrome = useTranslations('chrome');
  const tSettings = useTranslations('settings');
  const tGateways = useTranslations('gateways');
  const { identities } = useNames();
  const contacts = useContactsStore((s) => s.contacts);
  const unlocked = useLockStore((s) => s.unlocked);
  const hasVault = useLockStore((s) => s.vaultStatus?.exists === true);
  const hasGateway = useProviderStore((s) => s.active !== null);
  const chooseTheme = useChooseTheme();

  return useMemo(() => {
    const { navigate, openSettings } = useRouteStore.getState();
    const Compose = ROUTE_META.compose.icon;
    const screens: Command[] = [
      {
        id: 'compose',
        group: 'screens',
        label: tNav('compose'),
        icon: <Compose aria-hidden="true" />,
        shortcut: shortcutLabel('N'),
        run: () => navigate('compose'),
      },
      ...FOLDER_ROUTES.map((route, index): Command => {
        const Icon = ROUTE_META[route].icon;
        return {
          id: route,
          group: 'screens',
          label: tNav(route),
          icon: <Icon aria-hidden="true" />,
          shortcut: shortcutLabel(String(index + 1)),
          run: () => navigate(route),
        };
      }),
    ];
    const vault: Command = unlocked
      ? {
          id: 'lock',
          group: 'actions',
          label: tChrome('lockAction'),
          icon: <Lock aria-hidden="true" />,
          shortcut: shortcutLabel('L'),
          run: () => void useLockStore.getState().lock(),
        }
      : {
          id: 'unlock',
          group: 'actions',
          label: tChrome('unlockAction'),
          icon: <LockOpen aria-hidden="true" />,
          run: askToUnlock,
        };
    const actions: Command[] = [
      // Before there is a vault, the first steps are the way to one.
      ...(hasVault || unlocked ? [vault] : []),
      ...(hasGateway
        ? [
            {
              id: 'sync',
              group: 'actions',
              label: tChrome('footerSyncNow'),
              icon: <RefreshCw aria-hidden="true" />,
              run: () => void useSyncStore.getState().triggerSync(),
            } as const,
          ]
        : []),
      {
        id: 'gateway',
        group: 'actions',
        label: tGateways('add'),
        icon: <PlugZap aria-hidden="true" />,
        run: addGateway,
      },
      ...SETTINGS_SECTIONS.map((section): Command => ({
        id: `settings-${section}`,
        group: 'actions',
        label: t('of', { of: tNav('settings'), what: tSettings('section', { section }) }),
        icon: <Settings aria-hidden="true" />,
        run: () => openSettings(section),
      })),
      ...THEMES.map(({ theme, label, icon: Icon }): Command => ({
        id: `theme-${theme}`,
        group: 'actions',
        label: t('of', { of: tSettings('themeLabel'), what: tSettings(label) }),
        icon: <Icon aria-hidden="true" />,
        run: () => chooseTheme(theme),
      })),
    ];
    return [
      ...screens,
      ...actions,
      ...identities.map(({ id, name, key }): Command => ({
        id: `identity-${id}`,
        group: 'identities',
        label: name,
        icon: <Fingerprint value={key} size={16} decorative />,
        run: () => useActiveIdentityStore.getState().setActiveIdentity(id),
      })),
      ...contacts.filter(hasAddress).map((contact): Command => ({
        id: `contact-${contact.ed25519_pub}`,
        group: 'contacts',
        label: contact.label,
        icon: <Fingerprint value={contact.fingerprint} size={16} decorative />,
        run: () => {
          // While something is being published, the composer shows that instead.
          useComposeStore.getState().prefillReply(contact);
          navigate('compose');
        },
      })),
    ];
  }, [
    t,
    tNav,
    tChrome,
    tSettings,
    tGateways,
    identities,
    contacts,
    unlocked,
    hasVault,
    hasGateway,
    addGateway,
  ]);
}
