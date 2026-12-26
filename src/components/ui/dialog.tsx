import * as DialogPrimitive from '@radix-ui/react-dialog';
import { X } from 'lucide-react';
import * as React from 'react';

import { cn } from '../../lib/cn';

const Dialog = DialogPrimitive.Root;
const DialogTrigger = DialogPrimitive.Trigger;
const DialogClose = DialogPrimitive.Close;

const DialogOverlay = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Overlay>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Overlay>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Overlay
    ref={ref}
    className={cn('fixed inset-0 z-50 bg-black/40 backdrop-blur-sm', className)}
    {...props}
  />
));
DialogOverlay.displayName = DialogPrimitive.Overlay.displayName;

// For a dialog that asks the user nothing, and may go when they do something else.
export const NO_QUESTION = { 'data-no-question': '' };

// Whether a dialog waits for the user. One that is closing does not.
export function isDialogOpen(): boolean {
  return (
    document.querySelector('[role="dialog"][data-state="open"]:not([data-no-question])') !== null
  );
}

// What had the focus last under all dialogs, and in each of them, menus aside. A dialog
// cannot find that out by itself: a field in it may have the focus before it knows that it
// is open, and a menu that opened it gives the focus back to its button only after that.
let lastBelow: HTMLElement | null = null;
const lastIn = new WeakMap<Element, HTMLElement>();
const note = (target: EventTarget | null): void => {
  if (!(target instanceof HTMLElement)) return;
  if (target.closest('[data-radix-popper-content-wrapper]') !== null) return;
  const dialog = target.closest('[role="dialog"]');
  if (dialog === null) lastBelow = target;
  else lastIn.set(dialog, target);
};
document.addEventListener('focusin', ({ target }) => note(target));
// A dialog that is open takes the focus back before it is anywhere else.
document.addEventListener('focusout', ({ relatedTarget }) => note(relatedTarget));

function giveFocusBack(): void {
  // What closed the dialog may have put the focus somewhere already.
  if (document.activeElement !== document.body) return;
  // It goes on in the dialog under this one, if there is one.
  const under = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].at(-1);
  const last = under === undefined ? lastBelow : lastIn.get(under);
  const isThere = last?.isConnected === true;
  (isThere ? last : (under ?? document.getElementById('main-content')))?.focus();
}

// The modal panel. Radix keeps the focus and the scrolling in it, closes it on Escape, and
// says to a screen reader what it is. It gives the focus back only to a trigger of its own,
// and most dialogs are opened by something else.
const DialogPanel = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content>
>(({ className, onCloseAutoFocus, ...props }, ref) => (
  <DialogPrimitive.Portal>
    <DialogOverlay />
    <DialogPrimitive.Content
      ref={ref}
      className={cn(
        'fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2',
        // What is in it may be higher than the window.
        'flex max-h-[calc(100%-2rem)] flex-col gap-4 overflow-y-auto',
        'rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-xl',
        // It has the focus while nothing in it does, which is nothing to point out.
        'outline-none!',
        className,
      )}
      onCloseAutoFocus={(event) => {
        // In development React takes a new panel down once and puts it up again.
        const isOpen = event.target instanceof Element && event.target.isConnected;
        if (!isOpen) onCloseAutoFocus?.(event);
        if (!isOpen && !event.defaultPrevented) giveFocusBack();
        event.preventDefault();
      }}
      {...props}
    />
  </DialogPrimitive.Portal>
));
DialogPanel.displayName = 'DialogPanel';

// The panel with a button that closes it.
const DialogContent = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Content> & {
    readonly closeLabel: string;
  }
>(({ children, closeLabel, ...props }, ref) => (
  <DialogPanel ref={ref} {...props}>
    {children}
    <DialogPrimitive.Close
      aria-label={closeLabel}
      className={cn(
        'absolute right-4 top-4 rounded-md p-1 text-muted-foreground transition-colors',
        'hover:bg-muted hover:text-foreground',
        'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2',
      )}
    >
      <X size={16} aria-hidden="true" />
    </DialogPrimitive.Close>
  </DialogPanel>
));
DialogContent.displayName = DialogPrimitive.Content.displayName;

function DialogHeader({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>): React.JSX.Element {
  return <div className={cn('flex flex-col gap-1.5 pr-6', className)} {...props} />;
}
DialogHeader.displayName = 'DialogHeader';

function DialogFooter({
  className,
  ...props
}: React.HTMLAttributes<HTMLDivElement>): React.JSX.Element {
  return (
    <div
      className={cn('flex flex-col-reverse gap-2 sm:flex-row sm:justify-end', className)}
      {...props}
    />
  );
}
DialogFooter.displayName = 'DialogFooter';

const DialogTitle = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Title>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Title>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Title
    ref={ref}
    className={cn('text-lg font-semibold text-foreground', className)}
    {...props}
  />
));
DialogTitle.displayName = DialogPrimitive.Title.displayName;

const DialogDescription = React.forwardRef<
  React.ElementRef<typeof DialogPrimitive.Description>,
  React.ComponentPropsWithoutRef<typeof DialogPrimitive.Description>
>(({ className, ...props }, ref) => (
  <DialogPrimitive.Description
    ref={ref}
    className={cn('text-sm text-muted-foreground', className)}
    {...props}
  />
));
DialogDescription.displayName = DialogPrimitive.Description.displayName;

export {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogTitle,
  DialogTrigger,
};
