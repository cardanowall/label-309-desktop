// The shell of the window: the sidebar beside the open screen. The user sets how wide the
// sidebar is, and the app remembers it. In a narrow window it comes when it is asked for.

import { type ReactElement, useEffect, useRef } from 'react';
import { useTranslations } from 'use-intl';

import { RestoreDialog } from './backup/restore-dialog';
import { CommandPalette } from './command-palette';
import { ConnectivityBanner } from './connectivity-banner';
import { RenderGuard } from './render-guard';
import { Screen } from './screen';
import { Sidebar } from './sidebar';
import { SidebarDrawer } from './sidebar-drawer';
import { LIST_DETAIL_MIN } from './list-detail-frame';
import { SplitPanes } from './split-panes';
import { Toaster } from './toaster';
import { UnlockDialog } from './unlock-dialog';
import { CopyAnnouncer } from './ui/copy-field';
import { VaultNotSavedBanner } from './vault-not-saved-banner';
import { WindowDrop } from './window-drop';
import { useAppBootstrap } from '../hooks/use-app-bootstrap';
import { useMenuEvents } from '../hooks/use-menu-events';
import { useNews } from '../hooks/use-news';
import { useIsNarrow } from '../hooks/use-is-narrow';
import { useOnboardingState } from '../hooks/use-onboarding';
import { DEFAULT_ROUTE } from '../routes';
import { useRouteStore } from '../stores/route-store';

const SIDEBAR = { usual: 232, min: 208, max: 360 };

export function AppShell(): ReactElement {
  useAppBootstrap();
  useMenuEvents();
  useNews();
  const tChrome = useTranslations('chrome');
  const route = useRouteStore((s) => s.route);
  const navigate = useRouteStore((s) => s.navigate);
  const isNarrow = useIsNarrow(SIDEBAR.min + LIST_DETAIL_MIN);

  // A new user begins with the first steps, not with an empty Inbox. This is decided once,
  // as soon as it is known whether there is a vault, and not when they went somewhere
  // else meanwhile.
  const onboarding = useOnboardingState();
  const landedRef = useRef(false);
  useEffect(() => {
    if (landedRef.current || !onboarding.hydrated) return;
    landedRef.current = true;
    if (onboarding.firstRun && useRouteStore.getState().route === DEFAULT_ROUTE) {
      navigate('get-started', { focus: 'suppress' });
    }
  }, [onboarding.hydrated, onboarding.firstRun, navigate]);

  return (
    <>
      {/* The single shared copy-confirmation live region for the whole app. */}
      <CopyAnnouncer />
      <Toaster />
      <CommandPalette />
      <RestoreDialog />
      <UnlockDialog />
      {/* Skip link: the first focusable element, jumping focus straight into the
          main content region. Visually hidden until it receives focus. */}
      <a
        href="#main-content"
        data-testid="skip-to-content"
        onClick={(event) => {
          event.preventDefault();
          document.getElementById('main-content')?.focus();
        }}
        className="sr-only focus:not-sr-only focus:fixed focus:left-3 focus:top-3 focus:z-50 focus:rounded-md focus:bg-primary focus:px-3 focus:py-2 focus:text-sm focus:font-medium focus:text-primary-foreground focus:shadow-md focus:outline-hidden focus:ring-2 focus:ring-ring"
      >
        {tChrome('skipToContent')}
      </a>
      <WindowDrop>
        <SplitPanes
          storageId="shell"
          width={SIDEBAR}
          restMin={LIST_DETAIL_MIN}
          alone={isNarrow ? 'rest' : undefined}
          dividerTestId="shell-resize-handle"
          className="bg-background text-foreground"
          first={<Sidebar />}
          rest={
            <main
              id="main-content"
              tabIndex={-1}
              aria-label={tChrome('mainLandmark')}
              className="flex h-full min-w-0 flex-1 flex-col overflow-hidden focus-visible:outline-hidden"
            >
              {isNarrow ? <SidebarDrawer /> : null}
              {/* What the user should know wherever they are, above the routed surface,
                which scrolls under it. */}
              <VaultNotSavedBanner />
              <ConnectivityBanner />
              <RenderGuard key={route}>
                <Screen route={route} />
              </RenderGuard>
            </main>
          }
        />
      </WindowDrop>
    </>
  );
}
