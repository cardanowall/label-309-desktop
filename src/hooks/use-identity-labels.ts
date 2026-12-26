// The shared identity-label merge. An identity's label is VAULT-SECRET: it never
// reaches the public `list_identities` projection. So every surface that wants to
// show a label (the sidebar list, the top-left switcher, the Identities detail)
// renders from the public projection and merges in the real label CLIENT-SIDE
// from the unlock-gated `list_identities_labeled` ({identity_id, label}) list.
//
// This hook is that merge, in ONE place, so the three surfaces stay consistent:
//   - the labeled query is `enabled` only while UNLOCKED — TanStack Query fetches
//     a freshly enabled query exactly once and does NOT poll, so it runs once on
//     unlock and is cleared on lock;
//   - it is keyed on the count of locks, and nothing is kept once no one shows it, so
//     what was read before a lock, or was still being read then, is gone after it. It
//     shares the `['identities-labeled']` key so all consumers share a single fetch +
//     cache entry and one invalidation re-labels them all;
//   - the resolver returns a real label ONLY when unlocked AND present in the
//     labeled list; otherwise the `lockedName(index)` placeholder. Locked stays
//     index-only, which is the security boundary — a real label must never appear
//     while locked.

import { useQuery } from '@tanstack/react-query';
import { useCallback, useMemo } from 'react';
import { useTranslations } from 'use-intl';

import { commands } from '../bindings';
import type { IdentityLabelDto } from '../bindings';
import { isOk } from '../lib/ipc';
import { useLockStore } from '../stores/lock-store';

// Shared so a mutation on any surface invalidates the one labeled query.
export const LABELS_QUERY_KEY = ['identities-labeled'] as const;

async function fetchLabels(): Promise<IdentityLabelDto[]> {
  const result = await commands.listIdentitiesLabeled();
  // Locked (the gate returns `locked`) or any failure: no labels, so every row
  // falls back to its placeholder name. The query is `enabled` only while
  // unlocked, so the locked arm is a belt-and-braces fallback.
  return isOk(result) ? result.data : [];
}

export interface IdentityLabels {
  // Whether the session is unlocked (labels are only merged while unlocked).
  readonly unlocked: boolean;
  // id → real label, populated only while unlocked.
  readonly labelById: ReadonlyMap<string, string>;
  // Resolve a row's display name: the real label when unlocked AND present,
  // else the `Identity N` placeholder. `index` is the row's zero-based position;
  // the placeholder is 1-based, matching the existing `lockedName` convention.
  readonly nameFor: (identityId: string, index: number) => string;
}

export function useIdentityLabels(): IdentityLabels {
  const t = useTranslations('identity');
  const unlocked = useLockStore((s) => s.unlocked);
  const locks = useLockStore((s) => s.locks);

  const { data: labels = [] } = useQuery({
    queryKey: [...LABELS_QUERY_KEY, unlocked, locks],
    queryFn: fetchLabels,
    enabled: unlocked,
    gcTime: 0,
  });

  const labelById = useMemo(() => {
    const map = new Map<string, string>();
    for (const entry of labels) {
      map.set(entry.identity_id, entry.label);
    }
    return map;
  }, [labels]);

  const nameFor = useCallback(
    (identityId: string, index: number): string => {
      const label = unlocked ? labelById.get(identityId) : undefined;
      return label ?? t('lockedName', { index: index + 1 });
    },
    [unlocked, labelById, t],
  );

  return { unlocked, labelById, nameFor };
}
