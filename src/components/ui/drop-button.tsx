// A large place to drop files on, that also opens the dialog to choose them. Which part of
// the window takes the drop is up to `useDropZone`: this only shows it.

import { FileUp } from 'lucide-react';
import { type ReactElement } from 'react';

import { cn } from '../../lib/cn';

export function DropButton({
  isHeldOver,
  prompt,
  heldOver,
  hint,
  onClick,
  testId,
}: {
  // Files are held over it.
  readonly isHeldOver: boolean;
  readonly prompt: string;
  // What it says instead while they are.
  readonly heldOver: string;
  readonly hint: string;
  readonly onClick: () => void;
  readonly testId: string;
}): ReactElement {
  return (
    // Raw <button>: nothing about it looks like one of the buttons.
    <button
      type="button"
      onClick={onClick}
      data-testid={testId}
      className={cn(
        'flex min-h-32 flex-col items-center justify-center gap-1 rounded-lg border border-dashed px-6 py-6 text-center motion-safe:transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
        isHeldOver ? 'border-primary bg-primary/5' : 'border-input bg-card hover:bg-muted/60',
      )}
    >
      <FileUp
        size={22}
        aria-hidden="true"
        className={cn('mb-1', isHeldOver ? 'text-primary' : 'text-muted-foreground')}
      />
      <span className="text-sm font-medium text-foreground">{isHeldOver ? heldOver : prompt}</span>
      <span className="max-w-sm text-xs text-balance text-muted-foreground">{hint}</span>
    </button>
  );
}
