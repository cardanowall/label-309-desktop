// One-time app bootstrap: seed the global stores from the core and let them follow it,
// from the start of the app to its end. Mounted once near the root, so the rest of the
// tree reads live state wherever the user is.

import { type QueryClient, useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';

import { readIdentitiesAgain } from './read-identities-again';
import { events } from '../bindings';
import { listening } from '../lib/ipc';
import { useChangesStore } from '../stores/changes-store';
import { useComposeStore } from '../stores/compose-store';
import { useContactsStore } from '../stores/contacts-store';
import { useDownloadStore } from '../stores/download-store';
import { useExplorerStore } from '../stores/explorer-store';
import { useInboxStore } from '../stores/inbox-store';
import { useKeychainStore } from '../stores/keychain-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { usePublicationsStore } from '../stores/publications-store';
import { useSyncStore } from '../stores/sync';
import { useThemeStore } from '../stores/theme-store';
import { useUpdateStore } from '../stores/update-store';

// All of these are stable Zustand actions. None waits for anything before it returns the
// way to end it.
const FOLLOWED = [
  useLockStore.getState().follow,
  useThemeStore.getState().follow,
  useProviderStore.getState().follow,
  useKeychainStore.getState().follow,
  useDownloadStore.getState().follow,
  useChangesStore.getState().follow,
  useSyncStore.getState().follow,
  useInboxStore.getState().follow,
  useExplorerStore.getState().followFeed,
  usePublicationsStore.getState().follow,
  useComposeStore.getState().follow,
  useUpdateStore.getState().follow,
];

// What came with a backup and changes otherwise only by what is done here, so that nothing
// else tells of it. The window that restored it may be another one by now.
function followArchive(queryClient: QueryClient): () => void {
  const readAgain = (): void => {
    void useContactsStore.getState().refresh();
    void useProviderStore.getState().refresh();
    void readIdentitiesAgain(queryClient);
  };
  return listening([events.archiveTaken.listen(readAgain)], readAgain);
}

export function useAppBootstrap(): void {
  const queryClient = useQueryClient();
  // No flag remembers that this ran already. In development React mounts, unmounts and
  // mounts again; every run detaches what it attached, also when that was still on its
  // way, so exactly one of each is left.
  useEffect(() => {
    const stops = [...FOLLOWED.map((follow) => follow()), followArchive(queryClient)];
    return () => {
      for (const stop of stops) stop();
    };
  }, [queryClient]);
}
