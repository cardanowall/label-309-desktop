// The settings: their parts at the left, and at the right the one that is open.

import { Database, Info, LockKeyhole, Server, SlidersHorizontal } from 'lucide-react';
import type { LucideIcon } from 'lucide-react';
import { useEffect, useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { SinglePaneFrame } from './list-detail-frame';
import { NavButton } from './nav-button';
import { AboutSettings } from './settings/about';
import { DataSettings } from './settings/data';
import { GatewaySettings } from './settings/gateways';
import { GeneralSettings } from './settings/general';
import { SecuritySettings } from './settings/security';
import { SETTINGS_SECTIONS, type SettingsSection } from '../routes';
import { useRouteStore } from '../stores/route-store';

const SECTIONS: Record<
  SettingsSection,
  { readonly icon: LucideIcon; readonly Content: () => ReactElement | null }
> = {
  general: { icon: SlidersHorizontal, Content: GeneralSettings },
  gateways: { icon: Server, Content: GatewaySettings },
  security: { icon: LockKeyhole, Content: SecuritySettings },
  data: { icon: Database, Content: DataSettings },
  about: { icon: Info, Content: AboutSettings },
};

export function SettingsView(): ReactElement {
  const t = useTranslations('settings');
  const tNav = useTranslations('nav');
  const open = useRouteStore((s) => s.settingsSection);
  const openSection = useRouteStore((s) => s.openSettings);
  const { Content } = SECTIONS[open];

  // Who comes to another part of the settings from elsewhere, as from the palette, goes on
  // at its name: what had the focus may be gone with the part before.
  const heading = useRef<HTMLHeadingElement>(null);
  const parts = useRef<HTMLElement>(null);
  const last = useRef(open);
  useEffect(() => {
    if (last.current === open) return;
    last.current = open;
    if (!parts.current?.contains(document.activeElement)) heading.current?.focus();
  }, [open]);
  return (
    <SinglePaneFrame ariaLabel={tNav('settings')}>
      <div className="flex min-h-0 flex-1 flex-col border-t border-border/60 sm:flex-row">
        <nav
          ref={parts}
          aria-label={t('sectionsLabel')}
          className="shrink-0 scroll-area border-border/60 p-2.5 max-sm:border-b sm:w-48 sm:border-r"
        >
          <ul className="flex gap-px sm:flex-col">
            {SETTINGS_SECTIONS.map((section) => (
              <li key={section}>
                <NavButton
                  icon={SECTIONS[section].icon}
                  label={t('section', { section })}
                  isCurrent={section === open}
                  onClick={() => openSection(section)}
                  data-testid={`settings-section-${section}`}
                />
              </li>
            ))}
          </ul>
        </nav>
        <div className="min-w-0 flex-1 scroll-area" key={open}>
          <div
            className="mx-auto flex min-h-full w-full max-w-2xl flex-col gap-4 px-6 py-5"
            data-testid="settings-content"
            data-section={open}
          >
            <h2
              ref={heading}
              tabIndex={-1}
              className="text-lg leading-6 font-semibold text-foreground outline-hidden"
            >
              {t('section', { section: open })}
            </h2>
            <Content />
          </div>
        </div>
      </div>
    </SinglePaneFrame>
  );
}
