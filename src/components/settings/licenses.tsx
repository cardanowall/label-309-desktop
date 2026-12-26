// The licences of what others made and the app has in it: the components at the left, and the
// texts of the one that is chosen beside them.

import { useQuery } from '@tanstack/react-query';
import { useMemo, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { SettingRow } from './rows';
import { RowList } from '../row-list';
import { Button } from '../ui/button';
import { CopyButton } from '../ui/copy-field';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from '../ui/dialog';
import { EmptyState } from '../ui/empty-state';
import { SearchField } from '../ui/search-field';
import { cn } from '../../lib/cn';
import { matching, titleOf, type Component, type Licenses } from '../../lib/licenses';

export function LicensesRow(): ReactElement {
  const t = useTranslations('settings');
  return (
    <SettingRow label={t('licensesLabel')} hint={t('licensesHint')} testId="settings-licenses">
      <Dialog>
        <DialogTrigger asChild>
          <Button variant="outline" size="sm" data-testid="settings-licenses-show">
            {t('licensesShow')}
          </Button>
        </DialogTrigger>
        <LicensesPanel />
      </Dialog>
    </SettingRow>
  );
}

function LicensesPanel(): ReactElement {
  const t = useTranslations('settings');
  const tChrome = useTranslations('chrome');
  const tVault = useTranslations('vault');
  const [typed, setTyped] = useState('');
  const [chosen, setChosen] = useState<string | null>(null);
  const { data = null } = useQuery({
    queryKey: ['licenses'],
    staleTime: Infinity,
    // It is as long as the rest of the app, and few look at it.
    queryFn: async (): Promise<Licenses> => (await import('../../licenses.json')).default,
  });
  const rows = useMemo(() => matching(data?.components ?? [], typed), [data, typed]);
  const open = rows.find((one) => titleOf(one) === chosen) ?? rows[0];
  return (
    <DialogContent
      closeLabel={tVault('dialogClose')}
      data-testid="licenses"
      className="h-[calc(100%-4rem)] max-w-5xl overflow-hidden"
    >
      <DialogHeader>
        <DialogTitle>{t('licensesLabel')}</DialogTitle>
        <DialogDescription>{t('licensesHint')}</DialogDescription>
      </DialogHeader>
      <div className="flex min-h-0 flex-1 rounded-lg border border-border">
        <div className="flex w-64 shrink-0 flex-col border-r border-border">
          <div className="border-b border-border p-2">
            <SearchField
              value={typed}
              onChange={setTyped}
              label={t('licensesSearch')}
              testId="licenses-search"
            />
          </div>
          <RowList
            rows={rows}
            idOf={titleOf}
            selectedId={open === undefined ? null : titleOf(open)}
            onSelect={setChosen}
            label={t('licensesLabel')}
            phase={data === null ? 'loading' : 'ready'}
            empty={<EmptyState title={tChrome('nothingFound')} />}
            testId="licenses-list"
            renderRow={(one, row, isOpen) => (
              <li
                key={row.id}
                {...row}
                data-testid="license-row"
                className={cn(
                  'absolute inset-x-0 flex flex-col justify-center gap-0.5 border-b border-border/60 px-3',
                  'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                  isOpen ? 'bg-primary/12' : 'hover:bg-foreground/4',
                )}
              >
                <span className="truncate text-sm font-medium">{titleOf(one)}</span>
                <span className="truncate text-xs text-muted-foreground">{one.license}</span>
              </li>
            )}
          />
        </div>
        {data === null || open === undefined ? null : (
          <Texts key={titleOf(open)} of={open} texts={data.texts} />
        )}
      </div>
    </DialogContent>
  );
}

function Texts({
  of,
  texts,
}: {
  readonly of: Component;
  readonly texts: Licenses['texts'];
}): ReactElement {
  const t = useTranslations('settings');
  const tChrome = useTranslations('chrome');
  return (
    <section
      aria-label={titleOf(of)}
      // It is scrolled with the keys when it has the focus.
      tabIndex={0}
      data-testid="license-texts"
      className="flex min-w-0 flex-1 flex-col gap-4 scroll-area p-4 select-text focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
    >
      <header className="flex flex-col gap-1">
        <h3 className="text-base font-semibold wrap-anywhere">{titleOf(of)}</h3>
        <p className="text-sm text-muted-foreground wrap-anywhere">{of.license}</p>
        <div className="flex items-center gap-2 text-xs">
          <span className="shrink-0 text-muted-foreground">{t('licensesSource')}</span>
          <span className="min-w-0 font-mono wrap-anywhere">{of.source}</span>
          <CopyButton
            value={of.source}
            label={tChrome('copyValue', { label: t('licensesSource') })}
            testId="license-source"
          />
        </div>
      </header>
      {of.texts.map((name) => (
        <pre
          key={name}
          lang="en"
          // The lines of most are 80 characters long, for which there is room.
          className="border-t border-border pt-4 font-mono text-[11px] leading-relaxed whitespace-pre-wrap wrap-anywhere text-foreground"
        >
          {texts[name]}
        </pre>
      ))}
    </section>
  );
}
