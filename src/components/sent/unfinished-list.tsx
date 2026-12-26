// The publications that are not finished, above the records: they have no record to show
// yet, and may be waiting for the user.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { PublicationDto_Serialize } from '../../bindings';
import { cn } from '../../lib/cn';
import { PublicationState, usePublicationTitle } from '../unfinished-publication';

export function UnfinishedList({
  publications,
  selectedId,
  onSelect,
}: {
  readonly publications: readonly PublicationDto_Serialize[];
  readonly selectedId: string | null;
  readonly onSelect: (id: string) => void;
}): ReactElement | null {
  const t = useTranslations('publication');
  const titleOf = usePublicationTitle();
  if (publications.length === 0) return null;
  return (
    <section
      aria-label={t('listHeading')}
      className="max-h-[40%] shrink-0 scroll-area border-b border-border bg-card"
    >
      <h2 className="px-4 pb-1 pt-2.5 text-xs font-medium text-muted-foreground">
        {t('listHeading')}
      </h2>
      <ul className="flex flex-col" data-testid="unfinished-list">
        {publications.map((publication) => (
          <li key={publication.id}>
            {/* Raw <button>: a full-width row of the list, like those of the records. */}
            <button
              type="button"
              onClick={() => onSelect(publication.id)}
              aria-current={publication.id === selectedId ? 'true' : undefined}
              data-state={publication.state}
              data-testid={`unfinished-row-${publication.id}`}
              className={cn(
                'flex h-10 w-full items-center gap-2 px-4 text-left',
                'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                publication.id === selectedId ? 'bg-primary/12' : 'hover:bg-foreground/4',
              )}
            >
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-foreground">
                {titleOf(publication.overview)}
              </span>
              <PublicationState publication={publication} />
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}
