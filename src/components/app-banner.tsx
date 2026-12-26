// A strip above the routed surface that stays for as long as what it tells of lasts. A
// toast would be gone before it is read.

import { type ReactElement } from 'react';

import { cn } from '../lib/cn';

export interface AppBannerProps {
  // `calm` tells how things are; the other two, that the user has something to do.
  readonly tone: 'calm' | 'warning' | 'error';
  readonly title: string;
  readonly body: string;
  readonly action?: {
    readonly label: string;
    readonly onClick: () => void;
    readonly disabled?: boolean;
  };
  // The name for tests: of the strip, and with `-cta` of its button.
  readonly testId: string;
  // Which state it is about.
  readonly state: string;
}

const PALETTE = {
  calm: 'border-border bg-muted text-muted-foreground',
  warning: 'border-warning bg-warning/10 text-warning-text',
  error: 'border-destructive bg-destructive/10 text-destructive-text',
} as const satisfies Record<AppBannerProps['tone'], string>;

export function AppBanner({
  tone,
  title,
  body,
  action,
  testId,
  state,
}: AppBannerProps): ReactElement {
  return (
    <div
      data-testid={testId}
      data-state={state}
      role={tone === 'calm' ? 'status' : 'alert'}
      className={cn(
        'flex items-start justify-between gap-3 border-b px-4 py-2 text-sm',
        PALETTE[tone],
      )}
    >
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="font-medium">{title}</span>
        <span className="text-xs opacity-90">{body}</span>
      </div>
      {action !== undefined ? (
        // Native <button>: it takes the tone of the strip with border-current and the
        // inherited text on no background, which no variant of Button does.
        <button
          type="button"
          onClick={action.onClick}
          disabled={action.disabled}
          data-testid={`${testId}-cta`}
          className="shrink-0 self-center rounded-md border border-current px-3 py-1 text-xs font-medium transition-opacity hover:opacity-80 disabled:opacity-50"
        >
          {action.label}
        </button>
      ) : null}
    </div>
  );
}
