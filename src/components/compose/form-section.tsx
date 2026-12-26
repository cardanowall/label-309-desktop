// A part of the form, under its name.

import { useId, type ReactElement, type ReactNode } from 'react';

export function FormSection({
  heading,
  hint,
  children,
}: {
  readonly heading: string;
  readonly hint?: string;
  readonly children: ReactNode;
}): ReactElement {
  const id = useId();
  return (
    <div role="group" aria-labelledby={id} className="flex flex-col gap-3">
      <div className="flex flex-col gap-0.5">
        <h2 id={id} className="text-sm font-semibold text-foreground">
          {heading}
        </h2>
        {hint === undefined ? null : <p className="text-sm text-muted-foreground">{hint}</p>}
      </div>
      {children}
    </div>
  );
}
