// For when identities have come, or one was changed: every surface reads them and their
// names anew.

import type { QueryClient } from '@tanstack/react-query';

import { IDENTITIES_QUERY_KEY } from './use-identities';
import { LABELS_QUERY_KEY } from './use-identity-labels';

export async function readIdentitiesAgain(queryClient: QueryClient): Promise<void> {
  const keys = [IDENTITIES_QUERY_KEY, LABELS_QUERY_KEY];
  // The first reading of all is not begun again when it is still on its way, and what comes
  // of it may be from before.
  await Promise.all(keys.map((queryKey) => queryClient.cancelQueries({ queryKey })));
  await Promise.all(keys.map((queryKey) => queryClient.invalidateQueries({ queryKey })));
}
