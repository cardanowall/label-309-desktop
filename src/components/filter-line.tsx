// A line over a list that shows only a part of what there is: which part, and the way back
// to everything.

import { X } from 'lucide-react';
import { type ReactElement } from 'react';

import { Button } from './ui/button';

export function FilterLine({
  text,
  resetLabel,
  onReset,
  testId,
}: {
  readonly text: string;
  readonly resetLabel: string;
  readonly onReset: () => void;
  readonly testId: string;
}): ReactElement {
  return (
    <div className="flex shrink-0 items-center gap-2 pb-1 pl-4 pr-3 text-xs">
      <span className="min-w-0 truncate font-medium text-primary" data-testid={testId}>
        {text}
      </span>
      <Button
        variant="ghost"
        size="icon-sm"
        className="ml-auto"
        onClick={onReset}
        aria-label={resetLabel}
        title={resetLabel}
        data-testid={`${testId}-reset`}
      >
        <X aria-hidden="true" />
      </Button>
    </div>
  );
}
