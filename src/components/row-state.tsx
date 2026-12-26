// How far a record is, in a word at the end of its row and beside its title.

import { CircleAlert, CircleCheck, CircleDashed, Clock, type LucideIcon } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { cn } from '../lib/cn';

export type StateTone = 'good' | 'done' | 'unknown' | 'waiting' | 'bad';

const TONES: Record<StateTone, { readonly icon: LucideIcon; readonly text: string }> = {
  good: { icon: CircleCheck, text: 'text-success-text' },
  done: { icon: CircleCheck, text: 'text-muted-foreground' },
  unknown: { icon: CircleDashed, text: 'text-muted-foreground' },
  waiting: { icon: Clock, text: 'text-warning-text' },
  bad: { icon: CircleAlert, text: 'text-destructive-text' },
};

export function RowState({
  tone,
  state,
  title,
  children,
}: {
  readonly tone: StateTone;
  // What tests and styles tell the states apart by.
  readonly state: string;
  // More about it, for who points at it.
  readonly title?: string;
  readonly children: string;
}): ReactElement {
  const { icon: Icon, text } = TONES[tone];
  return (
    <span
      data-testid="row-state"
      data-state={state}
      title={title}
      className={cn('inline-flex shrink-0 items-center gap-1 text-xs font-medium', text)}
    >
      <Icon size={13} aria-hidden="true" className="shrink-0" />
      {children}
    </span>
  );
}

// From here on the number of blocks over a record says nothing more to the user.
const SETTLED = 15;

// How deep under other blocks a record is: until it is deep enough, its block may still be
// replaced by another one. The number is what a gateway or an explorer reports, so it is never
// shown as something this device has made sure of.
export function DepthState({
  confirmations,
  always = false,
}: {
  // Decimal, as the core gives it.
  readonly confirmations: string;
  // Say it of a settled record too. In a list there is nothing to say of those.
  readonly always?: boolean;
}): ReactElement | null {
  const t = useTranslations('confirmation');
  const locale = useLocale();
  const count = Number(confirmations);
  // One that cannot be read counts for none.
  const depth = Number.isFinite(count) && count > 0 ? Math.floor(count) : 0;
  const depths = { count: depth, compact: depth.toLocaleString(locale) };
  if (depth >= SETTLED) {
    return always ? (
      <RowState tone="done" state="confirmed" title={t('confirmedDetail', depths)}>
        {t('confirmed')}
      </RowState>
    ) : null;
  }
  return depth === 0 ? (
    <RowState tone="unknown" state="unconfirmed">
      {t('unconfirmed')}
    </RowState>
  ) : (
    <RowState tone="waiting" state="confirming" title={t('confirmingDetail', depths)}>
      {t('confirming')}
    </RowState>
  );
}
