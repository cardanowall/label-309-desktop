// The sidebar: who the user is, a new record, the screens, and the state of the gateway.
// It stands beside the screen, or in the drawer where the window has no room for both.

import { Circle, CircleArrowUp, RefreshCw } from 'lucide-react';
import { type ReactElement, useEffect, useReducer } from 'react';
import { useFormatter, useLocale, useTranslations } from 'use-intl';

import { IdentityMenu } from './identity-menu';
import { NavButton } from './nav-button';
import { STAGE_TEXT } from './new-version';
import { Button } from './ui/button';
import { WindowStrip } from './window-strip';
import type { SyncConnectivity } from '../bindings';
import { NAV_SECTIONS, ROUTE_META, type NavSectionId, type Route } from '../routes';
import { cn } from '../lib/cn';
import { formatUsdMicros } from '../lib/money';
import { IS_MAC } from '../lib/platform';
import { useOnboardingState } from '../hooks/use-onboarding';
import { useInboxStore } from '../stores/inbox-store';
import { selectWaiting, usePublicationsStore } from '../stores/publications-store';
import { selectBalance, useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { useSyncStore } from '../stores/sync';
import { useUpdateStore } from '../stores/update-store';

const SECTION_LABEL_KEYS: Record<
  NavSectionId,
  'navSectionMail' | 'navSectionExplore' | 'navSectionManage'
> = {
  mail: 'navSectionMail',
  explore: 'navSectionExplore',
  manage: 'navSectionManage',
};

// What is said about the connection to the gateway.
const CONNECTIVITY_LABEL = {
  online: 'online',
  offline: 'offline',
  degraded: 'degraded',
  key_rejected: 'keyRejected',
  key_missing: 'keyMissing',
  key_unavailable: 'keyUnavailable',
  needs_unlock: 'needsUnlock',
  not_stored: 'notStored',
} as const satisfies Record<SyncConnectivity, string>;

function NavItem({
  route,
  testId,
  badge,
  note,
}: {
  readonly route: Route;
  readonly testId?: string;
  // How many there are, and what that says to a screen reader. `waits` when they need
  // the user.
  readonly badge?: { readonly count: number; readonly label: string; readonly waits?: boolean };
  readonly note?: string;
}): ReactElement {
  const tNav = useTranslations('nav');
  const active = useRouteStore((s) => s.route === route);
  const navigate = useRouteStore((s) => s.navigate);
  return (
    <li>
      <NavButton
        icon={ROUTE_META[route].icon}
        label={tNav(route)}
        isCurrent={active}
        onClick={() => navigate(route)}
        data-route={route}
        data-testid={testId}
      >
        {note === undefined ? null : (
          <span
            data-testid={`nav-note-${route}`}
            className="shrink-0 text-xs text-muted-foreground"
          >
            {note}
          </span>
        )}
        {badge === undefined || badge.count === 0 ? null : (
          <span
            data-testid={`nav-badge-${route}`}
            role="img"
            aria-label={badge.label}
            className={cn(
              'shrink-0 text-xs font-semibold tabular-nums',
              badge.waits
                ? 'rounded-full bg-warning px-1.5 text-warning-foreground'
                : 'text-foreground',
            )}
          >
            {badge.count > 99 ? '99+' : badge.count}
          </span>
        )}
      </NavButton>
    </li>
  );
}

// The moment of the last synchronization: seconds since 1970 in decimal, or null when
// there was none.
function syncedAt(unixSeconds: string | null): Date | null {
  const then = Number(unixSeconds ?? 0);
  return Number.isFinite(then) && then > 0 ? new Date(then * 1000) : null;
}

function GatewayState(): ReactElement {
  const t = useTranslations('chrome');
  const format = useFormatter();
  const locale = useLocale();
  const status = useSyncStore((s) => s.status);
  const triggerSync = useSyncStore((s) => s.triggerSync);
  const openSettings = useRouteStore((s) => s.openSettings);
  const gateway = useProviderStore((s) => s.active);
  const balance = useProviderStore(selectBalance);

  // How long ago that was grows without anything in a store changing.
  const [, tick] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    const id = setInterval(tick, 25_000);
    return () => clearInterval(id);
  }, []);

  // None until a gateway was asked, and while none is.
  const connectivity = status?.connectivity ?? null;
  const syncing = status?.syncing ?? false;
  const last = syncedAt(status?.last_synced_at ?? null);
  // While all is well, when it was says more than that it is.
  const label = syncing
    ? t('syncing')
    : connectivity === null
      ? t('notSyncing')
      : connectivity === 'online' && last !== null
        ? t('lastSynced', { when: format.relativeTime(last, { now: Date.now(), style: 'short' }) })
        : t(CONNECTIVITY_LABEL[connectivity]);

  return (
    <footer
      data-testid="sidebar-footer"
      className="flex flex-col gap-0.5 border-t border-border px-2 py-2 text-xs text-muted-foreground"
    >
      <button
        type="button"
        onClick={() => openSettings('gateways')}
        aria-label={t('footerOpenSettings')}
        data-testid="sidebar-provider-button"
        className="flex h-7 items-center justify-between gap-2 rounded-md px-2 text-left transition-colors hover:bg-foreground/5"
      >
        <span className="truncate" data-testid="sidebar-provider">
          {gateway?.label ?? t('noGateway')}
        </span>
        {balance === null ? null : (
          <span
            className="shrink-0 font-medium tabular-nums text-foreground"
            data-testid="sidebar-balance"
          >
            {formatUsdMicros(balance, locale)}
          </span>
        )}
      </button>
      <div className="flex h-7 items-center gap-2 pl-2">
        <Circle
          size={8}
          aria-hidden="true"
          className={cn(
            'shrink-0 fill-current',
            connectivity === 'online'
              ? 'text-success'
              : connectivity === null
                ? 'text-muted-foreground/50'
                : 'text-warning',
          )}
        />
        <span
          role="status"
          data-testid="sidebar-sync"
          data-connectivity={connectivity ?? 'none'}
          data-syncing={syncing ? 'true' : 'false'}
          className="min-w-0 flex-1 truncate"
          title={last?.toLocaleString(locale)}
        >
          {label}
        </span>
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={() => void triggerSync()}
          // Without a gateway there is nothing to read.
          disabled={gateway === null}
          aria-label={t('footerSyncNow')}
          data-testid="sidebar-sync-now"
          className="shrink-0 text-muted-foreground"
        >
          <RefreshCw aria-hidden="true" className={cn(syncing && 'motion-safe:animate-spin')} />
        </Button>
      </div>
    </footer>
  );
}

// A new version of the app, once there is one. What to do about it is in the settings.
function NewVersion(): ReactElement | null {
  const t = useTranslations('updates');
  const stage = useUpdateStore((s) => s.status?.stage);
  const openSettings = useRouteStore((s) => s.openSettings);
  if (stage === undefined || stage.kind === 'none') return null;
  const { kind, version } = stage;
  const text = {
    found: 'note',
    downloading: STAGE_TEXT.downloading,
    ready: 'noteReady',
    installing: STAGE_TEXT.installing,
  } as const;
  return (
    <div className="px-2 pb-1">
      <button
        type="button"
        onClick={() => openSettings('about')}
        data-testid="sidebar-new-version"
        data-stage={kind}
        className="flex h-8 w-full items-center gap-2 rounded-md px-2 text-left text-xs font-medium text-primary transition-colors hover:bg-foreground/5"
      >
        <CircleArrowUp size={14} aria-hidden="true" className="shrink-0" />
        <span className="min-w-0 truncate">{t(text[kind], { version })}</span>
      </button>
    </div>
  );
}

export function Sidebar(): ReactElement {
  const tNav = useTranslations('nav');
  const tChrome = useTranslations('chrome');
  const tPublication = useTranslations('publication');
  const navigate = useRouteStore((s) => s.navigate);
  const composing = useRouteStore((s) => s.route === 'compose');
  const unread = useInboxStore((s) => s.unreadCount);
  const waiting = usePublicationsStore(selectWaiting);
  const badges: Partial<Record<Route, { count: number; label: string; waits?: boolean }>> = {
    inbox: { count: unread, label: tChrome('unreadBadge', { n: unread }) },
    // Publications that stopped and need the user.
    sent: { count: waiting, label: tPublication('waitingBadge', { n: waiting }), waits: true },
  };
  const onboarding = useOnboardingState();
  const ComposeIcon = ROUTE_META.compose.icon;

  return (
    <aside
      aria-label={tChrome('sidebarLandmark')}
      data-testid="app-sidebar"
      className="flex h-full w-full min-w-0 flex-col bg-chrome"
    >
      <WindowStrip />
      <div
        className={cn(
          'flex min-h-0 flex-1 flex-col gap-3 scroll-area px-2.5 pb-3',
          !IS_MAC && 'pt-3',
        )}
      >
        <IdentityMenu />
        <nav aria-label={tChrome('navAriaLabel')} className="flex flex-col gap-3">
          <Button
            onClick={() => navigate('compose')}
            aria-current={composing ? 'page' : undefined}
            data-route="compose"
            data-testid="compose-cta"
            className="w-full"
          >
            <ComposeIcon aria-hidden="true" />
            {tNav('compose')}
          </Button>
          {/* The first steps, until they are done. */}
          {onboarding.hydrated && onboarding.active ? (
            <ul>
              <NavItem
                route="get-started"
                testId="nav-getstarted"
                note={tChrome('getStartedProgress', {
                  done: onboarding.completedCount,
                  total: onboarding.coreTotal,
                })}
              />
            </ul>
          ) : null}
          {NAV_SECTIONS.map((section) => (
            <ul
              key={section.id}
              aria-label={tChrome(SECTION_LABEL_KEYS[section.id])}
              data-testid={`nav-section-${section.id}`}
              className="flex flex-col gap-px"
            >
              {section.routes.map((route) => (
                <NavItem key={route} route={route} badge={badges[route]} />
              ))}
            </ul>
          ))}
        </nav>
      </div>
      <NewVersion />
      <GatewayState />
    </aside>
  );
}
