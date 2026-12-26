// Files that are dropped on the window anywhere become a record that is being composed. The
// parts of a screen that take files themselves come first.

import { FileUp } from 'lucide-react';
import { useCallback, useEffect, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import { events, type ChosenFileDto } from '../bindings';
import { listening } from '../lib/ipc';
import { useDropZone } from '../lib/use-drop-zone';
import { useComposeStore } from '../stores/compose-store';
import { useRouteStore } from '../stores/route-store';
import { useToastStore } from '../stores/toast-store';

export function WindowDrop({ children }: { readonly children: ReactNode }): ReactElement {
  const t = useTranslations('compose');
  const navigate = useRouteStore((s) => s.navigate);
  const say = useToastStore((s) => s.say);
  const compose = useCallback(
    (files: readonly ChosenFileDto[]) => {
      if (!useComposeStore.getState().composeOf(files)) {
        say({ tone: 'problem', text: t('composeIsTaken') });
      }
      navigate('compose');
    },
    [navigate, say, t],
  );
  // Whether they were dropped or chosen in the dialog of the system.
  useEffect(
    () =>
      listening(
        [
          events.filesNotTaken.listen(({ payload }) =>
            say({ tone: 'problem', text: t('filesNotTaken', { ...payload }) }),
          ),
        ],
        () => undefined,
      ),
    [say, t],
  );
  const { zone, dragging } = useDropZone<HTMLDivElement>(compose);
  return (
    <div {...zone} data-testid="window-drop" className="relative h-full">
      {children}
      {dragging ? (
        // What is under the pointer has to stay the window.
        <div
          data-testid="window-drop-overlay"
          className="pointer-events-none absolute inset-0 z-40 flex items-center justify-center bg-background/85"
        >
          <p className="flex flex-col items-center gap-3 rounded-xl border-2 border-dashed border-primary bg-card px-10 py-8 text-base font-medium text-foreground">
            <FileUp size={28} aria-hidden="true" className="text-primary" />
            {t('dropToCompose')}
          </p>
        </div>
      ) : null}
    </div>
  );
}
