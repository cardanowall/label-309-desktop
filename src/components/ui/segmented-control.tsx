import * as RadioGroupPrimitive from '@radix-ui/react-radio-group';
import * as React from 'react';

import { cn } from '../../lib/cn';

// A horizontal segmented control for a single choice among a few short options
// (a MODE, not a toggle-with-side-effects). Built on a Radix RadioGroup so it
// carries real radiogroup semantics — one accessible group name, roving
// arrow-key focus, single selection — instead of a hand-rolled button row.
// The selected segment lifts out of the muted track; each segment is a full
// hit target, as wide as the widest of them. Pair with SegmentedControlItem, one per option.
const SegmentedControl = React.forwardRef<
  React.ComponentRef<typeof RadioGroupPrimitive.Root>,
  React.ComponentPropsWithoutRef<typeof RadioGroupPrimitive.Root>
>(({ className, ...props }, ref) => (
  <RadioGroupPrimitive.Root
    ref={ref}
    orientation="horizontal"
    className={cn(
      'inline-grid w-full auto-cols-[minmax(0,1fr)] grid-flow-col gap-0.5 rounded-lg bg-foreground/6 p-0.5',
      className,
    )}
    {...props}
  />
));
SegmentedControl.displayName = 'SegmentedControl';

const SegmentedControlItem = React.forwardRef<
  React.ComponentRef<typeof RadioGroupPrimitive.Item>,
  React.ComponentPropsWithoutRef<typeof RadioGroupPrimitive.Item>
>(({ className, children, ...props }, ref) => (
  <RadioGroupPrimitive.Item
    ref={ref}
    className={cn(
      'truncate rounded-md px-2 py-1 text-center text-sm font-medium text-muted-foreground motion-safe:transition-colors',
      'hover:text-foreground',
      'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1',
      'data-[state=checked]:bg-background data-[state=checked]:text-foreground data-[state=checked]:shadow-sm',
      'disabled:cursor-not-allowed disabled:opacity-50',
      className,
    )}
    {...props}
  >
    {children}
  </RadioGroupPrimitive.Item>
));
SegmentedControlItem.displayName = 'SegmentedControlItem';

export { SegmentedControl, SegmentedControlItem };
