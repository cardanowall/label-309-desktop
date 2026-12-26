import { ChevronRight } from 'lucide-react';
import { useId, useState, type ReactElement, type ReactNode } from 'react';

import { cn } from '../../lib/cn';

// Something that most people do not need, folded under its name.
export function Disclosure({
  label,
  testId,
  startsOpen = false,
  children,
}: {
  readonly label: string;
  readonly testId: string;
  readonly startsOpen?: boolean;
  readonly children: ReactNode;
}): ReactElement {
  const [isOpen, setIsOpen] = useState(startsOpen);
  const id = useId();
  return (
    <section className="flex flex-col gap-4 border-t border-border pt-3">
      <h3>
        {/* Raw <button>: a heading that folds, not a button among others. */}
        <button
          type="button"
          onClick={() => setIsOpen(!isOpen)}
          aria-expanded={isOpen}
          aria-controls={id}
          data-testid={testId}
          className="flex items-center gap-1 rounded-sm text-sm font-medium text-muted-foreground hover:text-foreground focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2"
        >
          <ChevronRight
            size={16}
            aria-hidden="true"
            className={cn('motion-safe:transition-transform', isOpen && 'rotate-90')}
          />
          {label}
        </button>
      </h3>
      <div id={id} hidden={!isOpen} className={cn(isOpen && 'flex flex-col gap-5')}>
        {isOpen ? children : null}
      </div>
    </section>
  );
}
