// TanStack Query provider for command-backed reads. The stores own their own
// reactive lifecycle (they subscribe to core events), but one-shot command reads that
// the UI displays go through Query so caching, loading, and error state share one
// pattern.
//
// Defaults are tuned for a local IPC backend: there is no network tab to refocus
// against, so refetch-on-window-focus is off, and command reads are cheap and
// deterministic, so a short stale time avoids redundant round-trips without
// risking staleness on data the core can change underneath us. By default Query also
// holds everything back while the computer is offline, which the core never needs: what
// is on this device is read without a network.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { useState, type ReactElement, type ReactNode } from 'react';

function makeQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      mutations: { networkMode: 'always' },
      queries: {
        networkMode: 'always',
        refetchOnWindowFocus: false,
        retry: 1,
        staleTime: 30_000,
      },
    },
  });
}

export function AppQueryClientProvider({ children }: { children: ReactNode }): ReactElement {
  // One client per app instance, created lazily so it survives re-renders but is
  // not shared across hypothetical multiple roots.
  const [client] = useState(makeQueryClient);
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}
