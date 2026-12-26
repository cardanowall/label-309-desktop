// Shows the messages of the toast store. Radix announces them, keeps one open while the
// pointer or the focus is on it, and lets F8 move the focus to them.

import * as ToastPrimitive from '@radix-ui/react-toast';
import { CircleAlert, CircleCheck, X } from 'lucide-react';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { useToastStore } from '../stores/toast-store';

// With something to do about it, there has to be time to decide.
const SHOWN_MS = 4_000;
const SHOWN_WITH_ACTION_MS = 8_000;

export function Toaster(): ReactElement {
  const t = useTranslations('chrome');
  const toasts = useToastStore((s) => s.toasts);
  const dismiss = useToastStore((s) => s.dismiss);
  return (
    <ToastPrimitive.Provider label={t('messages')} swipeDirection="right">
      {toasts.map(({ id, tone, text, action }) => (
        <ToastPrimitive.Root
          key={id}
          open
          onOpenChange={(open) => {
            if (!open) dismiss(id);
          }}
          duration={action === undefined ? SHOWN_MS : SHOWN_WITH_ACTION_MS}
          type={tone === 'problem' ? 'foreground' : 'background'}
          data-testid="toast"
          data-tone={tone}
          className="motion-safe:animate-rise-in flex items-center gap-2 rounded-lg border border-border bg-popover py-2 pl-3 pr-1.5 text-popover-foreground shadow-lg"
        >
          {tone === 'problem' ? (
            <CircleAlert size={16} aria-hidden="true" className="shrink-0 text-destructive-text" />
          ) : (
            <CircleCheck size={16} aria-hidden="true" className="shrink-0 text-success-text" />
          )}
          <ToastPrimitive.Description className="min-w-0 flex-1 break-words text-sm">
            {text}
          </ToastPrimitive.Description>
          {action === undefined ? null : (
            <ToastPrimitive.Action altText={action.label} asChild>
              <Button variant="ghost" size="sm" className="text-primary" onClick={action.run}>
                {action.label}
              </Button>
            </ToastPrimitive.Action>
          )}
          <ToastPrimitive.Close asChild>
            <Button variant="ghost" size="icon-sm" aria-label={t('dismissMessage')}>
              <X aria-hidden="true" />
            </Button>
          </ToastPrimitive.Close>
        </ToastPrimitive.Root>
      ))}
      <ToastPrimitive.Viewport className="fixed bottom-4 right-4 z-50 flex w-96 max-w-[calc(100vw-2rem)] flex-col gap-2 outline-hidden" />
    </ToastPrimitive.Provider>
  );
}
