// The sidebar of a narrow window. It lies over the screen when it is asked for, and goes
// as soon as the user has gone somewhere by it.

import { Menu } from 'lucide-react';
import { useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Sidebar } from './sidebar';
import { Button } from './ui/button';
import {
  Dialog,
  DialogDescription,
  DialogPanel,
  DialogTitle,
  DialogTrigger,
  NO_QUESTION,
} from './ui/dialog';
import { useRouteStore } from '../stores/route-store';

export function SidebarDrawer(): ReactElement {
  const t = useTranslations('chrome');
  const visits = useRouteStore((s) => s.visits);
  // It is open as long as the user is where they were when they opened it.
  const [openedAt, setOpenedAt] = useState<number | null>(null);
  return (
    <Dialog open={openedAt === visits} onOpenChange={(is) => setOpenedAt(is ? visits : null)}>
      <div className="flex h-9 shrink-0 items-center border-b border-border bg-chrome px-2">
        <DialogTrigger asChild>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('showNavigation')}
            title={t('showNavigation')}
            data-testid="show-navigation"
          >
            <Menu aria-hidden="true" />
          </Button>
        </DialogTrigger>
      </div>
      <DialogPanel
        {...NO_QUESTION}
        className="left-0 top-0 h-full max-h-none w-72 max-w-[85vw] translate-x-0 translate-y-0 gap-0 rounded-none border-y-0 border-l-0 p-0"
      >
        <DialogTitle className="sr-only">{t('sidebarLandmark')}</DialogTitle>
        <DialogDescription className="sr-only">{t('navAriaLabel')}</DialogDescription>
        <Sidebar />
      </DialogPanel>
    </Dialog>
  );
}
