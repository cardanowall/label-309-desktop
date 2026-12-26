// What a check came to: a mark and a few words, and under them whole sentences.

import { CircleAlert, CircleCheck, CircleHelp, Clock, type LucideIcon } from 'lucide-react';
import { type ReactElement, type ReactNode } from 'react';

import { cn } from '../../lib/cn';

export type OutcomeTone = 'good' | 'waiting' | 'unknown' | 'bad';

const TONES: Record<OutcomeTone, { readonly icon: LucideIcon; readonly text: string }> = {
  good: { icon: CircleCheck, text: 'text-success-text' },
  waiting: { icon: Clock, text: 'text-warning-text' },
  unknown: { icon: CircleHelp, text: 'text-muted-foreground' },
  bad: { icon: CircleAlert, text: 'text-destructive-text' },
};

export function Outcome({
  tone,
  title,
  testId,
  data,
  children,
}: {
  readonly tone: OutcomeTone;
  readonly title: string;
  readonly testId: string;
  readonly data?: Readonly<Record<`data-${string}`, string | undefined>>;
  // Paragraphs.
  readonly children?: ReactNode;
}): ReactElement {
  const { icon: Icon, text } = TONES[tone];
  return (
    <div
      role="status"
      {...data}
      data-tone={tone}
      data-testid={testId}
      className="flex items-start gap-3"
    >
      <Icon size={26} aria-hidden="true" className={cn('shrink-0', text)} />
      <div className="flex min-w-0 flex-1 flex-col gap-1 text-sm text-foreground">
        <p className="text-lg leading-6 font-semibold">{title}</p>
        {children}
      </div>
    </div>
  );
}

// Why there is no answer at all, with the way on where there is one.
export function NoOutcome({
  testId,
  children,
  action,
}: {
  readonly testId: string;
  readonly children: string;
  readonly action?: ReactNode;
}): ReactElement {
  return (
    <div className="flex flex-col items-start gap-3">
      <p role="alert" data-testid={testId} className="text-sm text-destructive-text">
        {children}
      </p>
      {action}
    </div>
  );
}
