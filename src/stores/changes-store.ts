// What the core has said changed.
//
// A screen that shows something of the core's data reads it again when one of these
// numbers rises. They rise wherever the user is, from the start of the app to its end,
// so a screen needs no listener of its own.

import { create } from 'zustand';

import { events } from '../bindings';
import { listening } from '../lib/ipc';

interface ChangesState {
  // The records changed: some came, went or moved, or the chain got higher.
  records: number;
  // The records are those of another gateway now. `records` rises with it.
  feed: number;
  // What the Inbox shows changed: a message was found or marked, a sender was blocked,
  // a contact was renamed.
  inbox: number;
  // A publication of this device got further.
  sent: number;

  // Listen to the core until the returned function is called.
  follow: () => () => void;
}

type Change = 'records' | 'feed' | 'inbox' | 'sent';

export const useChangesStore = create<ChangesState>((set) => {
  const rise = (...changed: Change[]): void => {
    set((state) => Object.fromEntries(changed.map((change) => [change, state[change] + 1])));
  };

  return {
    records: 0,
    feed: 0,
    inbox: 0,
    sent: 0,

    follow: () => {
      // What a screen has read before the core could be heard may be old already.
      const stops = [
        listening(
          [
            events.recordsChanged.listen(({ payload }) => {
              if (payload.another_feed) rise('records', 'feed');
              else rise('records');
            }),
          ],
          () => rise('records', 'feed'),
        ),
        listening([events.inboxChanged.listen(() => rise('inbox'))], () => rise('inbox')),
        listening([events.sentLifecycleChanged.listen(() => rise('sent'))], () => rise('sent')),
      ];
      return () => {
        for (const stop of stops) stop();
      };
    },
  };
});

// Call `react` when one of `watched` rises, until the returned function is called.
export function onChange(watched: readonly Change[], react: () => void): () => void {
  return useChangesStore.subscribe((now, before) => {
    if (watched.some((change) => now[change] !== before[change])) react();
  });
}
