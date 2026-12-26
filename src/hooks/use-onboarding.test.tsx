// @vitest-environment jsdom

// Onboarding derivation. The hook is the single source of truth over the lock +
// provider stores and the identity projection; these pin the load-bearing rules:
// first-run = no vault; the three CORE steps drive `active`; the API-key step is
// advisory and never keeps onboarding open on its own; and completing the three
// core steps flips `active` to false.
//
// Assertions are on the derived state (per-step done/current, active, firstRun,
// completedCount), never on copy.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, renderHook, waitFor } from '@testing-library/react';
import { type ReactElement, type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const invokeMock = vi.fn();

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, args?: unknown) => invokeMock(cmd, args),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import { useOnboardingState, type OnboardingStepId } from './use-onboarding';
import type { ProviderDto_Serialize, VaultStatusDto_Serialize } from '../bindings';
import { lockedVault, NO_VAULT } from '../test-support/lock-status';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';

function vaultStatus(exists: boolean): VaultStatusDto_Serialize {
  return exists ? lockedVault('passphrase') : NO_VAULT;
}

function providerFor(hasKey: boolean): ProviderDto_Serialize {
  return {
    id: 'p-1',
    label: 'GW',
    base_url: 'https://gw.example/api/v1',
    has_key: hasKey,
    account: 'account-1',
    is_active: true,
    created_at: '0',
    probe: null,
    health: null,
  };
}

function wrapper({ children }: { readonly children: ReactNode }): ReactElement {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

// Seed the stores + the identity projection for one scenario.
function seed(opts: {
  vaultExists: boolean;
  identityCount: number;
  providers: ProviderDto_Serialize[];
  active: ProviderDto_Serialize | null;
}): void {
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd === 'list_identities') {
      return Promise.resolve(
        Array.from({ length: opts.identityCount }, (_, i) => ({
          identity_id: `id-${i}`,
          ed25519_pub: 'ab'.repeat(32),
          x25519_pub: '11'.repeat(32),
          xwing_pub: '22'.repeat(32),
          fingerprint: 'ab'.repeat(32),
          age_recipient: 'age1x',
          age1pqc_recipient: 'age1pqc1x',
          archived: false,
          created_at: '0',
        })),
      );
    }
    return Promise.resolve(null);
  });
  useLockStore.setState({
    unlocked: opts.identityCount > 0,
    vaultStatus: vaultStatus(opts.vaultExists),
  });
  useProviderStore.setState({
    providers: opts.providers,
    active: opts.active,
    balanceByAccount: {},
    hydrated: true,
  });
}

function doneMap(
  steps: readonly { id: OnboardingStepId; done: boolean }[],
): Record<string, boolean> {
  return Object.fromEntries(steps.map((s) => [s.id, s.done]));
}

beforeEach(() => {
  invokeMock.mockReset();
  useLockStore.setState({ unlocked: false, vaultStatus: null });
  useProviderStore.setState({
    providers: [],
    active: null,
    balanceByAccount: {},
    hydrated: false,
  });
});

afterEach(cleanup);

describe('useOnboardingState', () => {
  it('a brand-new install is first-run and active with every step to do', async () => {
    seed({ vaultExists: false, identityCount: 0, providers: [], active: null });
    const { result } = renderHook(() => useOnboardingState(), { wrapper });

    await waitFor(() => expect(result.current.hydrated).toBe(true));
    expect(result.current.firstRun).toBe(true);
    expect(result.current.active).toBe(true);
    expect(result.current.completedCount).toBe(0);
    const done = doneMap(result.current.steps);
    expect(done).toEqual({ vault: false, identity: false, provider: false, apiKey: false });
    // The first not-done step (vault) is current; the rest are not.
    expect(result.current.steps.find((s) => s.current)?.id).toBe('vault');
  });

  it('marks the vault step done once a vault exists and advances "current" to identity', async () => {
    seed({ vaultExists: true, identityCount: 0, providers: [], active: null });
    const { result } = renderHook(() => useOnboardingState(), { wrapper });

    await waitFor(() => expect(result.current.hydrated).toBe(true));
    expect(result.current.firstRun).toBe(false);
    expect(doneMap(result.current.steps).vault).toBe(true);
    expect(result.current.completedCount).toBe(1);
    expect(result.current.steps.find((s) => s.current)?.id).toBe('identity');
    // Still active: two core steps remain.
    expect(result.current.active).toBe(true);
  });

  it('the API-key step is advisory: the three core steps done make onboarding inactive even without a key', async () => {
    seed({
      vaultExists: true,
      identityCount: 1,
      providers: [providerFor(false)],
      active: providerFor(false),
    });
    const { result } = renderHook(() => useOnboardingState(), { wrapper });

    await waitFor(() => expect(result.current.hydrated).toBe(true));
    await waitFor(() => expect(doneMap(result.current.steps).identity).toBe(true));

    // All three core steps done → onboarding is no longer active, even though the
    // API key is not set.
    expect(result.current.active).toBe(false);
    expect(result.current.completedCount).toBe(3);
    expect(doneMap(result.current.steps).apiKey).toBe(false);
    // The advisory step is the "current" one, but it does not keep onboarding open.
    expect(result.current.steps.find((s) => s.current)?.id).toBe('apiKey');
  });

  it('flips active to false when the last core step (provider) completes', async () => {
    seed({ vaultExists: true, identityCount: 1, providers: [], active: null });
    const { result } = renderHook(() => useOnboardingState(), { wrapper });

    await waitFor(() => expect(doneMap(result.current.steps).identity).toBe(true));
    // Provider still missing → active.
    expect(result.current.active).toBe(true);

    // Completing the provider step (store transition) flips active to false.
    act(() => {
      useProviderStore.setState({ providers: [providerFor(true)], active: providerFor(true) });
    });
    await waitFor(() => expect(result.current.active).toBe(false));
    expect(doneMap(result.current.steps).provider).toBe(true);
    expect(doneMap(result.current.steps).apiKey).toBe(true);
  });

  it('has no gateway while none of those there are is in use', async () => {
    seed({ vaultExists: true, identityCount: 1, providers: [providerFor(true)], active: null });
    const { result } = renderHook(() => useOnboardingState(), { wrapper });
    await waitFor(() => expect(doneMap(result.current.steps).identity).toBe(true));
    expect(doneMap(result.current.steps).provider).toBe(false);
    expect(result.current.active).toBe(true);
  });

  it('knows nothing yet when the identities could not be read', async () => {
    seed({ vaultExists: true, identityCount: 1, providers: [], active: null });
    invokeMock.mockImplementation((cmd: string) =>
      cmd === 'list_identities'
        ? Promise.reject({ code: 'internal', message: 'x' })
        : Promise.resolve(null),
    );
    const { result } = renderHook(() => useOnboardingState(), { wrapper });
    await waitFor(() => expect(invokeMock).toHaveBeenCalledWith('list_identities', undefined));
    await act(() => new Promise((resolve) => setTimeout(resolve)));
    expect(result.current.hydrated).toBe(false);
  });
});
