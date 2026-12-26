// Something the user has to know before they go on.

import { TriangleAlert } from 'lucide-react';
import { type ReactElement } from 'react';

export function Notice({
  testId,
  children,
}: {
  readonly testId: string;
  readonly children: string;
}): ReactElement {
  return (
    <p
      role="note"
      data-testid={testId}
      className="flex items-start gap-2 rounded-lg border border-warning bg-warning/10 p-3 text-sm text-warning-text"
    >
      <TriangleAlert size={16} aria-hidden="true" className="mt-0.5 shrink-0" />
      <span>{children}</span>
    </p>
  );
}
