// The GLOBAL active *publishing* identity — the single source of truth for
// "which identity am I acting as" across the switcher, the Compose "Publish as"
// selector, and anywhere else that publishes. It holds ONLY a public identity
// id (never any secret), lives entirely in the webview, and makes NO IPC/core
// call: it is pure client-side selection state.
//
// This is DISTINCT from the inbox store's `activeIdentityId`, which is an inbox
// FILTER scope with an explicit "all identities" (null) option — that one chooses
// what the inbox list shows, not who publishes. They are deliberately separate
// concerns and never share state.
//
// The selected id is reconciled against the live identity list whenever that
// list loads or changes (see `reconcileActiveIdentity`): the lead identity is
// default-selected when nothing is chosen yet, and a selection that no longer
// exists (after an archive removed or hid it) is dropped and re-pointed at
// the lead. Consumers that already hold the identity list call the reconcile from
// an effect via the `useActiveIdentitySync` hook.

import { useEffect } from 'react';

import { create } from 'zustand';

import type { IdentityProjection } from '../bindings';

interface ActiveIdentityState {
  // The chosen publishing identity id, or null when nothing is (yet) selected —
  // e.g. before the list has loaded, or while no identity exists.
  activeIdentityId: string | null;
  // Set (or clear) the active publishing identity. A bare setter: callers pass a
  // concrete id when the user chooses one, or null to clear.
  setActiveIdentity: (id: string | null) => void;
  // Reconcile the selection against the current identity list. Pure selection
  // logic, no IPC:
  //   - nothing selected yet → default-select the LEAD (first non-archived, else
  //     first; null when the list is empty);
  //   - the selected id is gone from the list → re-point at the lead;
  //   - the selected id is still present → leave it untouched.
  reconcileActiveIdentity: (identities: readonly IdentityProjection[]) => void;
}

// The lead identity to act as by default: the first non-archived one, else the
// first identity, else null for an empty list. The same "first non-archived, else
// first" rule the switcher heading uses to name the lead.
function leadIdentityId(identities: readonly IdentityProjection[]): string | null {
  const active = identities.find((i) => !i.archived);
  if (active !== undefined) return active.identity_id;
  return identities.length > 0 ? identities[0]!.identity_id : null;
}

// The identity the user acts as: the chosen one, or the lead while none of these is
// chosen. Every surface that names it asks here, so all of them name the same.
export function activeIdentityOf(
  identities: readonly IdentityProjection[],
  activeIdentityId: string | null,
): IdentityProjection | null {
  const id = identities.some((one) => one.identity_id === activeIdentityId)
    ? activeIdentityId
    : leadIdentityId(identities);
  return identities.find((one) => one.identity_id === id) ?? null;
}

export const useActiveIdentityStore = create<ActiveIdentityState>((set, get) => ({
  activeIdentityId: null,

  setActiveIdentity: (id: string | null) => set({ activeIdentityId: id }),

  reconcileActiveIdentity: (identities: readonly IdentityProjection[]) => {
    const current = get().activeIdentityId;
    const stillPresent = current !== null && identities.some((i) => i.identity_id === current);
    if (stillPresent) {
      // The current selection is valid; do not override a deliberate choice.
      return;
    }
    // Nothing selected, or the selection vanished (archived): fall back to
    // the lead. A no-op `set` to the same value is cheap, so we always assign.
    set({ activeIdentityId: leadIdentityId(identities) });
  },
}));

// Drive the reconcile from a component that owns the identity list. Re-runs
// whenever the list reference changes (a re-fetch after a mutation), so a default
// selection lands once the list loads and a removed/archived selection is
// re-pointed at the lead. Keep this mounted in ONE place per list query to avoid
// duplicate reconciles racing each other.
//
// It deliberately SKIPS an empty list. A TanStack query's data defaults to `[]`
// while it loads, and that transient empty render is indistinguishable here from a
// genuinely empty vault — reconciling against it would wipe a valid selection the
// instant the surface mounts (before the rows arrive). With no identities there is
// nothing to default to anyway, and every consumer already falls back to the lead
// when the active id is absent from its list, so leaving the selection untouched
// until real rows arrive is both safe and correct. The pure
// `reconcileActiveIdentity` still clears on empty for any direct caller that wants
// that.
export function useActiveIdentitySync(identities: readonly IdentityProjection[]): void {
  const reconcile = useActiveIdentityStore((s) => s.reconcileActiveIdentity);
  useEffect(() => {
    if (identities.length === 0) return;
    reconcile(identities);
  }, [identities, reconcile]);
}
