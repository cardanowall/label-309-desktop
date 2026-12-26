// A place in a list of places: the screens in the sidebar, the parts of the settings.

import { type LucideIcon } from 'lucide-react';
import { type ComponentPropsWithoutRef, type ReactElement, type ReactNode } from 'react';

import { cn } from '../lib/cn';

export function NavButton({
  icon: Icon,
  label,
  isCurrent,
  children,
  ...button
}: {
  readonly icon: LucideIcon;
  readonly label: string;
  readonly isCurrent: boolean;
  // What stands after the label.
  readonly children?: ReactNode;
} & Omit<ComponentPropsWithoutRef<'button'>, 'type' | 'className' | 'children'>): ReactElement {
  return (
    <button
      {...button}
      type="button"
      aria-current={isCurrent ? 'page' : undefined}
      className={cn(
        'flex h-8 w-full items-center gap-2.5 rounded-md px-2 text-sm transition-colors',
        isCurrent
          ? 'bg-foreground/9 font-medium text-foreground'
          : 'text-foreground/85 hover:bg-foreground/5',
      )}
    >
      <Icon
        size={16}
        aria-hidden="true"
        className={cn('shrink-0', isCurrent ? 'text-primary' : 'text-muted-foreground')}
      />
      <span className="min-w-0 flex-1 truncate text-left">{label}</span>
      {children}
    </button>
  );
}
