// One row of a list, the same in every list: who or what it is about and when, and under
// it what is in it and how far it is.

import { type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import type { RowProps } from './row-list';
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from './ui/context-menu';
import { cn } from '../lib/cn';

export function ListRow({
  row,
  testId,
  selected,
  isNew = false,
  newLabel,
  picture,
  title,
  mark,
  isMono = false,
  isMuted = false,
  time,
  detail,
  state,
  menu,
  data,
}: {
  readonly row: RowProps;
  readonly testId: string;
  readonly selected: boolean;
  // Whether the user has not opened it yet, and how a screen reader says that.
  readonly isNew?: boolean;
  readonly newLabel?: string;
  // What stands for it: a fingerprint or an icon.
  readonly picture: ReactNode;
  readonly title: string;
  // What there is to know of the title itself, as an icon beside it.
  readonly mark?: ReactNode;
  // For a title that is an identifier, and one that is only the lack of a name.
  readonly isMono?: boolean;
  readonly isMuted?: boolean;
  readonly time: string | null;
  readonly detail: ReactNode;
  // How far it is, in a word.
  readonly state?: ReactNode;
  // The items of its menu.
  readonly menu?: ReactNode;
  // What tests and styles tell the rows apart by.
  readonly data?: Readonly<Record<`data-${string}`, string>>;
}): ReactElement {
  const t = useTranslations('chrome');
  const line = (
    <li
      {...row}
      {...data}
      data-testid={testId}
      data-selected={selected ? 'true' : 'false'}
      className={cn(
        'absolute inset-x-0 flex items-center gap-2.5 border-b border-border/60 pl-4 pr-3',
        'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
        selected ? 'bg-primary/12' : 'hover:bg-foreground/4 data-[state=open]:bg-foreground/4',
      )}
    >
      {isNew ? (
        <span
          role="img"
          aria-label={newLabel}
          className="absolute left-1.5 size-2 rounded-full bg-primary"
        />
      ) : null}
      <span className="flex size-7 shrink-0 items-center justify-center text-muted-foreground">
        {picture}
      </span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="flex items-center gap-2">
          <span className="flex min-w-0 flex-1 items-center gap-1">
            <span
              className={cn(
                'truncate text-sm',
                isNew ? 'font-semibold' : 'font-medium',
                isMono && 'font-mono text-xs',
                isMuted && 'text-muted-foreground',
              )}
            >
              {title}
            </span>
            {mark}
          </span>
          {time === null ? null : (
            <span className="shrink-0 text-xs text-muted-foreground">{time}</span>
          )}
        </span>
        <span className="flex items-center gap-2 text-xs text-muted-foreground">
          <span className="min-w-0 flex-1 truncate">{detail}</span>
          {state}
        </span>
      </span>
    </li>
  );
  if (menu === undefined) return line;
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>{line}</ContextMenuTrigger>
      <ContextMenuContent aria-label={t('moreActions')}>{menu}</ContextMenuContent>
    </ContextMenu>
  );
}
