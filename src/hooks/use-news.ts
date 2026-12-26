// What happened while the user was doing something else: the notification they clicked is
// shown, and a record that was not published is told of on whatever screen they are.

import { useEffect } from 'react';
import { useTranslations } from 'use-intl';

import type { Subject } from '../bindings';
import { events } from '../bindings';
import { listening } from '../lib/ipc';
import { useComposeStore } from '../stores/compose-store';
import { useInboxStore } from '../stores/inbox-store';
import { usePaletteStore } from '../stores/palette-store';
import { isUnfinished, usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { useSentStore, type SentSelection } from '../stores/sent-store';
import { useToastStore } from '../stores/toast-store';

function showInSent(selection: SentSelection): void {
  useSentStore.getState().show(selection);
  useRouteStore.getState().navigate('sent');
}

// Show a publication, or what it has become.
async function showPublication(id: string): Promise<void> {
  // It may have ended, or be not known yet, for the app has only just opened.
  const { visits } = useRouteStore.getState();
  const isTold = await usePublicationsStore.getState().learnEnd(id);
  if (useRouteStore.getState().visits !== visits) return;
  const [record] = usePublicationsStore.getState().ended[id] ?? [];
  if (record !== undefined) showInSent({ kind: 'record', rowId: record.poe_id });
  else if (isUnfinished(id) || !isTold) showInSent({ kind: 'publication', id });
  // Nothing was sent, so all there is of it is in the composer.
  else useRouteStore.getState().navigate('compose');
}

// Show what a notification was about.
function show(subject: Subject): void {
  // It was not chosen in the palette.
  usePaletteStore.getState().setOpen(false);
  switch (subject.kind) {
    case 'inbox':
      useInboxStore.getState().show(subject.tx_hash ?? null);
      useRouteStore.getState().navigate('inbox');
      break;
    case 'sent':
      showInSent({ kind: 'record', rowId: subject.poe_id });
      break;
    case 'publication':
      void showPublication(subject.id);
  }
}

// Whether what the user has before them says what became of the record.
function isSaid(poeId: string): boolean {
  const { route } = useRouteStore.getState();
  const { selection } = useSentStore.getState();
  const composed = useComposeStore.getState().published;
  return (
    (route === 'sent' && selection?.kind === 'record' && selection.rowId === poeId) ||
    (route === 'compose' && composed.some((one) => one.record.poe_id === poeId))
  );
}

export function useNews(): void {
  const t = useTranslations('sent');
  const say = useToastStore((s) => s.say);
  useEffect(
    () =>
      listening(
        [
          events.notificationOpened.listen(({ payload }) => show(payload)),
          events.sentLifecycleChanged.listen(({ payload }) => {
            const { poe_id: rowId, has_just_failed: hasJustFailed } = payload;
            if (!hasJustFailed || isSaid(rowId)) return;
            say({
              tone: 'problem',
              text: t('failedToast'),
              action: { label: t('show'), run: () => showInSent({ kind: 'record', rowId }) },
            });
          }),
        ],
        () => undefined,
      ),
    [say, t],
  );
}
