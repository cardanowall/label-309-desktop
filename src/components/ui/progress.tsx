import * as React from 'react';

import { cn } from '../../lib/cn';

// A minimal, accessible progress bar. There is no `@radix-ui/react-progress`
// dependency, so this is a hand-rolled `role="progressbar"` with the ARIA value
// trio and a filled inner track. The fill colour keys off `tone` so callers can
// signal an approaching / breached budget without reaching for a class token.
export type ProgressTone = 'normal' | 'warning' | 'danger';

const FILL_TONE: Record<ProgressTone, string> = {
  normal: 'bg-primary',
  warning: 'bg-warning',
  danger: 'bg-destructive',
};

export interface ProgressProps extends Omit<React.HTMLAttributes<HTMLDivElement>, 'role'> {
  // Fill percentage, 0 to 100. Out-of-range and non-finite inputs are clamped.
  // `null` when there is no telling how far it is: the bar moves without filling.
  readonly value: number | null;
  readonly tone?: ProgressTone;
}

export function Progress({
  value,
  tone = 'normal',
  className,
  ...rest
}: ProgressProps): React.ReactElement {
  const known = value !== null;
  const clamped = known ? Math.max(0, Math.min(100, Number.isFinite(value) ? value : 0)) : 100;
  return (
    <div
      role="progressbar"
      aria-valuenow={known ? Math.round(clamped) : undefined}
      aria-valuemin={0}
      aria-valuemax={100}
      className={cn('h-2 w-full overflow-hidden rounded-full bg-muted', className)}
      {...rest}
    >
      <div
        className={cn(
          'h-full rounded-full',
          known ? 'motion-safe:transition-[width]' : 'opacity-40 motion-safe:animate-pulse',
          FILL_TONE[tone],
        )}
        style={{ width: `${clamped}%` }}
      />
    </div>
  );
}
