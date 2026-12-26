import * as React from 'react';

import { cn } from '../../lib/cn';

// The shared single-line text field. Views must route interactive text entry
// through this primitive rather than a raw <input> so focus ring, disabled,
// placeholder, and invalid styling stay consistent. It forwards every native
// input attribute (type, value, onChange, aria-*, ref), so it is a drop-in for a
// raw <input>. An aria-invalid field is tinted with the destructive token.
const Input = React.forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  ({ className, type = 'text', ...props }, ref) => (
    <input
      ref={ref}
      type={type}
      className={cn(
        'flex h-8 w-full rounded-md border border-input bg-background px-2.5 py-1 text-sm text-foreground shadow-xs transition-colors placeholder:text-muted-foreground focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-destructive/30',
        className,
      )}
      {...props}
    />
  ),
);
Input.displayName = 'Input';

export { Input };
