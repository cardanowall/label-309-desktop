// A gateway as the core tells of it, and what a look at it may have found.

import type { ProbeReport_Serialize, ProviderDto_Serialize } from '../bindings';

export function gatewayWith(changes: Partial<ProviderDto_Serialize> = {}): ProviderDto_Serialize {
  return {
    id: 'g-1',
    label: 'Work',
    base_url: 'https://gateway.example/api/v1',
    has_key: true,
    account: 'account-1',
    is_active: true,
    created_at: '1700000000',
    probe: null,
    health: null,
    ...changes,
  };
}

export function lookedAt(found: {
  readonly conforming: boolean;
  readonly key_rejected: boolean;
  // Whether there was a key to look at it with; the vault may have been closed.
  readonly has_used_key?: boolean;
}): ProbeReport_Serialize {
  const { conforming, key_rejected, has_used_key = true } = found;
  const balance = key_rejected ? 'warn' : 'pass';
  return {
    conforming,
    key_rejected,
    badge: {
      storage: false,
      resumable_upload: false,
      batch_publish: false,
      record_sse: false,
      balance_sse: false,
      record_count: false,
      webhooks: false,
      looks_like_label309: conforming,
      engine_version: null,
      contract_version: null,
      overall: conforming ? 'pass' : 'fail',
    },
    checks: [{ id: 'balance-auth', verdict: has_used_key ? balance : 'skipped', detail: '' }],
    probed_at: '1700000000',
  };
}

export function answeredOn(network: string): NonNullable<ProviderDto_Serialize['health']> {
  return {
    status: 'ok',
    version: '0.1.0',
    network,
    cardano_tip_height: null,
    cardano_tip_age_seconds: null,
    db_ok: true,
    checked_at: '1700000000',
  };
}
