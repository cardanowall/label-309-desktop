// The identities of the vault as they can be seen while it is locked too: ids, public
// keys, no labels (see `use-identity-labels.ts` for those). Every surface reads them
// here, so all of them show the same list and one invalidation renews it everywhere.

import { useQuery, type UseQueryResult } from '@tanstack/react-query';

import { commands } from '../bindings';
import type { IdentityProjection } from '../bindings';
import { isOk, settled } from '../lib/ipc';
import { useLockStore } from '../stores/lock-store';

export const IDENTITIES_QUERY_KEY = ['identities'] as const;

const NONE: readonly IdentityProjection[] = [];

async function fetchIdentities(): Promise<readonly IdentityProjection[]> {
  const result = await settled(commands.listIdentities());
  if (isOk(result)) return result.data ?? NONE;
  // That it could not be read does not mean that there is none.
  throw new Error(result.error.message);
}

export function useIdentitiesQuery(): UseQueryResult<readonly IdentityProjection[]> {
  const unlocked = useLockStore((s) => s.unlocked);
  // The core also tells of a lock when a vault that was not open is put aside, and then
  // these are the identities of another vault.
  const locks = useLockStore((s) => s.locks);
  return useQuery({
    queryKey: [...IDENTITIES_QUERY_KEY, unlocked, locks],
    queryFn: fetchIdentities,
    // It is a file of this device: what kept it from being read does not go by itself.
    retry: false,
  });
}

export function useIdentities(): readonly IdentityProjection[] {
  return useIdentitiesQuery().data ?? NONE;
}
