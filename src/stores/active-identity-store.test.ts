// Active-identity store: the global publishing-identity selection. These pin the
// reconcile rules (default-select the lead, prefer non-archived, drop a vanished
// selection) and the bare setter. Assertions are on STORE STATE, never DOM.

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import type { IdentityProjection } from '../bindings';
import { useActiveIdentityStore } from './active-identity-store';

function identity(id: string, archived = false): IdentityProjection {
  return {
    identity_id: id,
    ed25519_pub: 'aa'.repeat(32),
    x25519_pub: 'bb'.repeat(32),
    xwing_pub: 'cc'.repeat(1216),
    fingerprint: 'aa'.repeat(32),
    age_recipient: 'age1example',
    age1pqc_recipient: 'age1pqc1example',
    archived,
    created_at: '2026-01-01T00:00:00Z',
  };
}

const A = '11111111-1111-4111-8111-111111111111';
const B = '22222222-2222-4222-8222-222222222222';
const C = '33333333-3333-4333-8333-333333333333';

beforeEach(() => {
  useActiveIdentityStore.setState({ activeIdentityId: null });
});

afterEach(() => {
  useActiveIdentityStore.setState({ activeIdentityId: null });
});

describe('active-identity store reconcile', () => {
  it('default-selects the lead (first non-archived) when nothing is selected', () => {
    useActiveIdentityStore.getState().reconcileActiveIdentity([identity(A), identity(B)]);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe(A);
  });

  it('prefers the first NON-ARCHIVED over an earlier archived identity', () => {
    // A is archived, B is active: the lead must be B, not the list-order-first A.
    useActiveIdentityStore
      .getState()
      .reconcileActiveIdentity([identity(A, true), identity(B), identity(C)]);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe(B);
  });

  it('keeps a still-present selection untouched', () => {
    useActiveIdentityStore.setState({ activeIdentityId: B });
    useActiveIdentityStore
      .getState()
      .reconcileActiveIdentity([identity(A), identity(B), identity(C)]);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe(B);
  });

  it('re-points at the lead when the active id vanishes from the list', () => {
    // C was selected, then removed (archived); reconcile drops it and falls
    // back to the lead (first non-archived) of the new list.
    useActiveIdentityStore.setState({ activeIdentityId: C });
    useActiveIdentityStore.getState().reconcileActiveIdentity([identity(A), identity(B)]);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe(A);
  });

  it('clears the selection to null when the list becomes empty', () => {
    useActiveIdentityStore.setState({ activeIdentityId: A });
    useActiveIdentityStore.getState().reconcileActiveIdentity([]);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBeNull();
  });

  it('setActiveIdentity sets the id', () => {
    useActiveIdentityStore.getState().setActiveIdentity(B);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBe(B);
    useActiveIdentityStore.getState().setActiveIdentity(null);
    expect(useActiveIdentityStore.getState().activeIdentityId).toBeNull();
  });
});
