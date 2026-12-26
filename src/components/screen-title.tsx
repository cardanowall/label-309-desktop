// The name of the screen, its only <h1>. Going to a screen moves the focus here, which
// announces it and starts the Tab order at its content.

import { useEffect, useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { useRouteStore } from '../stores/route-store';
import { isDialogOpen } from './ui/dialog';

export function ScreenTitle(): ReactElement {
  const tNav = useTranslations('nav');
  const route = useRouteStore((s) => s.route);
  const arrive = useRouteStore((s) => s.arrive);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    // A dialog keeps the focus.
    if (arrive() && !isDialogOpen()) heading.current?.focus();
  }, [route, arrive]);
  return (
    <h1
      ref={heading}
      tabIndex={-1}
      data-testid="route-heading"
      className="min-w-0 truncate text-base font-semibold text-foreground outline-hidden"
    >
      {tNav(route)}
    </h1>
  );
}
