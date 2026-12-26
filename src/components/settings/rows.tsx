// What the settings are made of: rows with the name of a thing at the left and what sets it
// at the right, a few of them in one frame.

import { useId, type ReactElement, type ReactNode } from 'react';

export function SettingRows({ children }: { readonly children: ReactNode }): ReactElement {
  return (
    <div className="divide-y divide-border/60 rounded-lg border border-border bg-card">
      {children}
    </div>
  );
}

export function SettingRow({
  label,
  hint,
  isLive = false,
  testId,
  data,
  children,
}: {
  readonly label: string;
  // What it is for, or how it is now.
  readonly hint?: string | undefined;
  // Whether the hint changes by itself, so that a screen reader has to say it again.
  readonly isLive?: boolean;
  readonly testId: string;
  readonly data?: Readonly<Record<`data-${string}`, string>>;
  readonly children: ReactNode;
}): ReactElement {
  const labelId = useId();
  const hintId = useId();
  return (
    <div
      {...data}
      role="group"
      aria-labelledby={labelId}
      aria-describedby={hint === undefined ? undefined : hintId}
      data-testid={testId}
      className="flex min-h-12 flex-wrap items-center gap-x-6 gap-y-2 px-4 py-2.5"
    >
      <div className="flex min-w-40 flex-1 flex-col gap-0.5">
        <span id={labelId} className="text-sm font-medium text-foreground">
          {label}
        </span>
        {hint === undefined ? null : (
          <span
            id={hintId}
            role={isLive ? 'status' : undefined}
            className="text-xs text-pretty text-muted-foreground"
          >
            {hint}
          </span>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2">{children}</div>
    </div>
  );
}
