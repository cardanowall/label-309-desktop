// What the pane beside a list shows of the row that is open: at the top who or what it is
// about, then what it is for, and the technical side folded under it.

import { type ReactElement, type ReactNode } from 'react';

import { cn } from '../lib/cn';

// The scrolled content of the pane. With a `key` of the row that is open, another row
// starts at its top.
export function DetailBody({
  testId,
  data,
  children,
}: {
  readonly testId: string;
  readonly data?: Readonly<Record<`data-${string}`, string>>;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <div className="min-h-0 flex-1 scroll-area">
      <div
        {...data}
        data-testid={testId}
        className="mx-auto flex w-full max-w-3xl flex-col gap-6 px-6 py-5"
      >
        {children}
      </div>
    </div>
  );
}

// While no row is open.
export function NothingSelected({
  testId,
  children,
}: {
  readonly testId: string;
  readonly children: string;
}): ReactElement {
  return (
    <div data-testid={testId} className="flex min-h-0 flex-1 items-center justify-center p-6">
      <p className="max-w-60 text-center text-sm text-balance text-muted-foreground">{children}</p>
    </div>
  );
}

export function DetailHeader({
  picture,
  title,
  mark,
  isMono = false,
  subtitle,
  state,
}: {
  readonly picture?: ReactNode;
  readonly title: string;
  // What there is to know of the title itself, as an icon beside it.
  readonly mark?: ReactNode;
  // For a title that is an identifier.
  readonly isMono?: boolean;
  readonly subtitle?: ReactNode;
  readonly state?: ReactNode;
}): ReactElement {
  return (
    <div className="flex items-start gap-3">
      {picture === undefined ? null : (
        <span className="flex size-10 shrink-0 items-center justify-center text-muted-foreground">
          {picture}
        </span>
      )}
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <h2
            data-testid="detail-title"
            className={cn(
              'min-w-0 font-semibold text-foreground',
              isMono ? 'truncate font-mono text-sm leading-6' : 'text-lg leading-6 break-words',
            )}
          >
            {title}
          </h2>
          {mark}
        </div>
        {subtitle === undefined ? null : (
          <div className="flex flex-wrap items-center gap-x-3 text-sm text-muted-foreground">
            {subtitle}
            {state}
          </div>
        )}
      </div>
    </div>
  );
}

// A list of what is known about it, one thing a line.
export function Facts({ children }: { readonly children: ReactNode }): ReactElement {
  return (
    <dl className="grid grid-cols-[minmax(6rem,max-content)_1fr] gap-x-5 gap-y-1.5 text-sm leading-6">
      {children}
    </dl>
  );
}

export function Fact({
  label,
  testId,
  children,
}: {
  readonly label: string;
  readonly testId?: string;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd
        className="flex min-h-6 min-w-0 flex-wrap items-center gap-x-2 wrap-anywhere text-foreground"
        data-testid={testId}
      >
        {children}
      </dd>
    </>
  );
}

// A part of the content under a heading of its own.
export function DetailSection({
  heading,
  testId,
  children,
}: {
  readonly heading: string;
  readonly testId: string;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <section className="flex flex-col gap-2" data-testid={testId}>
      <h3 className="text-sm font-semibold text-foreground">{heading}</h3>
      {children}
    </section>
  );
}

// A line like those of `CopyField`, for what nobody needs to copy.
export function PlainField({
  label,
  testId,
  children,
}: {
  readonly label: string;
  readonly testId: string;
  readonly children: string;
}): ReactElement {
  return (
    <div className="flex min-h-7 items-center gap-2 text-xs">
      <span className="w-24 shrink-0 break-words hyphens-auto text-muted-foreground">{label}</span>
      <span className="text-foreground" data-testid={testId}>
        {children}
      </span>
    </div>
  );
}
