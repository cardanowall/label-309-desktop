// What keeps the feed of the gateway from being read, or its key from being used, for as long
// as it does, and the way out if there is one.
//
// Being offline is a normal mode: browsing, verifying and the Inbox work, and reading
// goes on by itself. A gateway that lets nobody read without a key is not at fault
// either while the vault is locked. The rest needs the user.
//
// Most gateways show their records to everybody. That the keychain withholds the key is told
// there as well, for nothing can be published without it. It comes before the rest: the
// gateway can be put in order only by an app that can use it.

import type { ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { SyncConnectivity } from '../bindings';
import { useKeychainStore } from '../stores/keychain-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { useSyncStore } from '../stores/sync';
import { askToUnlock } from '../stores/unlock-store';
import { AppBanner, type AppBannerProps } from './app-banner';

// What the button does, if there is one.
type WayOut = 'settings' | 'unlock' | 'keychain' | 'again' | null;

const STATES = {
  offline: {
    tone: 'calm',
    title: 'offlineTitle',
    body: 'offlineBody',
    wayOut: null,
  },
  needs_unlock: {
    tone: 'calm',
    title: 'needsUnlockTitle',
    body: 'needsUnlockBody',
    wayOut: 'unlock',
  },
  key_missing: {
    tone: 'warning',
    title: 'keyMissingTitle',
    body: 'keyMissingBody',
    wayOut: 'settings',
  },
  key_unavailable: {
    tone: 'warning',
    title: 'keyUnavailableTitle',
    body: 'keyUnavailableBody',
    wayOut: 'keychain',
  },
  key_rejected: {
    tone: 'error',
    title: 'keyRejectedTitle',
    body: 'keyRejectedBody',
    wayOut: 'settings',
  },
  not_stored: {
    tone: 'warning',
    title: 'notStoredTitle',
    body: 'notStoredBody',
    wayOut: 'again',
  },
  degraded: {
    tone: 'warning',
    title: 'degradedTitle',
    body: 'degradedBody',
    wayOut: 'settings',
  },
} as const satisfies Record<
  Exclude<SyncConnectivity, 'online'>,
  { tone: AppBannerProps['tone']; title: string; body: string; wayOut: WayOut }
>;

export function ConnectivityBanner(): ReactElement | null {
  const t = useTranslations('connectivity');
  // Null until a gateway was asked, and while none is.
  const connectivity = useSyncStore((s) => s.status?.connectivity ?? null);
  const triggerSync = useSyncStore((s) => s.triggerSync);
  const { isWithheld, isAsking, askAgain } = useKeychainStore();
  const hasKey = useProviderStore((s) => s.providers.some((one) => one.has_key));
  const unlocked = useLockStore((s) => s.unlocked);
  const openSettings = useRouteStore((s) => s.openSettings);

  // An unlock has the feed read anew, and until that is done the last word about it is of
  // the time before.
  const isPast = connectivity === 'needs_unlock' && unlocked;
  const ofFeed = connectivity === 'online' || isPast ? null : connectivity;
  const trouble = isWithheld && hasKey ? 'key_unavailable' : ofFeed;
  if (trouble === null) return null;
  const state = STATES[trouble];

  const actionOf = (wayOut: WayOut): Pick<AppBannerProps, 'action'> => {
    switch (wayOut) {
      case 'settings':
        return { action: { label: t('openSettings'), onClick: () => openSettings('gateways') } };
      case 'unlock':
        return { action: { label: t('unlock'), onClick: askToUnlock } };
      case 'keychain':
        return {
          action: { label: t('tryAgain'), onClick: () => void askAgain(), disabled: isAsking },
        };
      case 'again':
        return { action: { label: t('tryAgain'), onClick: () => void triggerSync() } };
      case null:
        return {};
    }
  };

  return (
    <AppBanner
      testId="connectivity-banner"
      state={trouble}
      tone={state.tone}
      title={t(state.title)}
      body={t(state.body)}
      {...actionOf(state.wayOut)}
    />
  );
}
