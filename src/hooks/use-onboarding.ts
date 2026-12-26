// Derived first-run / onboarding state. A single source of truth over the
// already-seeded global stores (lock, provider) plus the locked-readable
// identity projection, so the "Get started" surface, the sidebar re-entry item,
// the switcher CTA, and the auto-landing effect all agree without any new IPC.
//
// The three CORE steps (vault, identity, provider) drive whether onboarding is
// still active; the API-key step is advisory (publish-enabling, never blocking —
// you can browse, verify, and receive without one), so it never keeps the
// checklist open on its own. First run = no vault yet.

import { useMemo } from 'react';

import { useIdentitiesQuery } from './use-identities';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';

// The step ids, in checklist order. The three core steps precede the advisory
// API-key step.
export const CORE_STEP_IDS = ['vault', 'identity', 'provider'] as const;
export type OnboardingStepId = (typeof CORE_STEP_IDS)[number] | 'apiKey';

export interface OnboardingStep {
  readonly id: OnboardingStepId;
  readonly done: boolean;
  // True for the FIRST not-done step (the one to do next). Exactly one step at
  // most is current.
  readonly current: boolean;
}

export interface OnboardingState {
  // Gate rendering on this so the checklist / landing never flashes before the
  // stores it reads have resolved.
  readonly hydrated: boolean;
  // Any of the three CORE steps incomplete. The whole guided surface hides once
  // vault + identity + provider are done (the API-key step is advisory).
  readonly active: boolean;
  // No vault exists yet — the brand-new install case that auto-lands on the
  // guided checklist.
  readonly firstRun: boolean;
  readonly steps: readonly OnboardingStep[];
  // How many of the CORE steps are done (drives the sidebar progress badge).
  readonly completedCount: number;
  // The total number of CORE steps (the badge denominator).
  readonly coreTotal: number;
}

export function useOnboardingState(): OnboardingState {
  // vault: the lock store's vault status. Hydrated once the one-shot vault_status
  // read has resolved (vaultStatus !== null).
  const vaultStatus = useLockStore((s) => s.vaultStatus);

  const identitiesQuery = useIdentitiesQuery();

  // provider: the one in use.
  const hasActive = useProviderStore((s) => s.active !== null);
  const providerHydrated = useProviderStore((s) => s.hydrated);
  const activeHasKey = useProviderStore((s) => s.active?.has_key === true);

  return useMemo(() => {
    const vaultDone = vaultStatus?.exists === true;
    const identityDone = (identitiesQuery.data?.length ?? 0) > 0;
    // The one the records are read from, and published through.
    const providerDone = hasActive;
    const apiKeyDone = activeHasKey;

    const doneById: Record<OnboardingStepId, boolean> = {
      vault: vaultDone,
      identity: identityDone,
      provider: providerDone,
      apiKey: apiKeyDone,
    };
    const order: readonly OnboardingStepId[] = [...CORE_STEP_IDS, 'apiKey'];
    // The first not-done step is "current"; everything after it is pending.
    const firstNotDone = order.find((id) => !doneById[id]) ?? null;

    const steps: OnboardingStep[] = order.map((id) => ({
      id,
      done: doneById[id],
      current: id === firstNotDone,
    }));

    // Onboarding is active while any CORE step is incomplete; the advisory
    // API-key step never keeps it open.
    const active = !(vaultDone && identityDone && providerDone);
    const completedCount = CORE_STEP_IDS.filter((id) => doneById[id]).length;

    // Identities that could not be read are not known to be missing.
    const hydrated = vaultStatus !== null && providerHydrated && identitiesQuery.isSuccess;

    return {
      hydrated,
      active,
      firstRun: !vaultDone,
      steps,
      completedCount,
      coreTotal: CORE_STEP_IDS.length,
    };
  }, [
    vaultStatus,
    identitiesQuery.data,
    identitiesQuery.isSuccess,
    hasActive,
    providerHydrated,
    activeHasKey,
  ]);
}
