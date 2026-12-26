import { type ReactElement, type ReactNode } from 'react';

import { cn } from '../../lib/cn';

// Shared empty-state primitive: a centered, dashed-border card carrying an
// optional icon, a title, an optional body, and an optional action (CTA).
//
// Every "nothing here yet" surface renders through this so spacing,
// iconography, typography, and CTA placement stay identical across the app
// instead of drifting into several subtly-different one-offs.
//
// Outer spacing is a per-consumer concern: surfaces sit against different
// chrome, so the margin is supplied by the caller via `className` rather than
// baked in here.
export interface EmptyStateProps {
  /** Decorative icon shown above the title. Render as `aria-hidden`. */
  readonly icon?: ReactNode;
  readonly title: string;
  readonly body?: string;
  /** CTA(s) rendered below the body — typically a button. */
  readonly action?: ReactNode;
  /** Stable hook for tests / consumers; set on the outer container. */
  readonly testId?: string;
  /** Extra classes merged onto the container — used for per-surface margins. */
  readonly className?: string;
  readonly 'aria-label'?: string;
  readonly 'aria-labelledby'?: string;
  readonly role?: string;
}

export function EmptyState({
  icon,
  title,
  body,
  action,
  testId,
  className,
  'aria-label': ariaLabel,
  'aria-labelledby': ariaLabelledBy,
  role,
}: EmptyStateProps): ReactElement {
  return (
    <div
      className={cn(
        'flex min-h-64 flex-1 flex-col items-center justify-center gap-2 px-6 py-12 text-center',
        className,
      )}
      data-testid={testId}
      role={role}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
    >
      {icon}
      <h2 className="text-base font-semibold text-foreground">{title}</h2>
      {body ? <p className="max-w-sm text-balance text-sm text-muted-foreground">{body}</p> : null}
      {action}
    </div>
  );
}
