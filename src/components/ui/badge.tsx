import * as React from 'react';

import { cn } from '../../lib/cn';

// A small pill/badge for a status or mode marker. Matches the visual weight of
// the recipient scheme chip (rounded-full, 11px, tinted background). Tones map
// to the theme's semantic colour tokens so light/dark both stay legible.
export type BadgeTone = 'neutral' | 'info' | 'success' | 'warning';

const TONE: Record<BadgeTone, string> = {
  neutral: 'bg-muted text-muted-foreground',
  info: 'bg-primary/10 text-primary',
  success: 'bg-success/10 text-success-text',
  warning: 'bg-warning/10 text-warning-text',
};

export interface BadgeProps extends React.HTMLAttributes<HTMLSpanElement> {
  readonly tone?: BadgeTone;
}

export function Badge({
  tone = 'neutral',
  className,
  children,
  ...rest
}: BadgeProps): React.ReactElement {
  return (
    <span
      className={cn(
        'inline-flex items-center rounded-full px-2 py-0.5 text-xs font-medium',
        TONE[tone],
        className,
      )}
      {...rest}
    >
      {children}
    </span>
  );
}
