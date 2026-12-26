import * as React from 'react';

import { cn } from '../../lib/cn';

// The shared multi-line text field. Views must route interactive multi-line
// entry (Merkle leaf lists, notes) through this primitive rather than a raw
// <textarea> so focus ring, disabled, placeholder, and invalid styling match the
// rest of the form controls. It forwards every native textarea attribute (value,
// onChange, rows, aria-*, ref), so it is a drop-in for a raw <textarea>.
const Textarea = React.forwardRef<
  HTMLTextAreaElement,
  React.TextareaHTMLAttributes<HTMLTextAreaElement>
>(({ className, ...props }, ref) => (
  <textarea
    ref={ref}
    className={cn(
      'flex min-h-20 w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground shadow-xs transition-colors placeholder:text-muted-foreground focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-destructive/30',
      className,
    )}
    {...props}
  />
));
Textarea.displayName = 'Textarea';

export { Textarea };
