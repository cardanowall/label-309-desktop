// A status of the sync as the core gives it after a turn that brought nothing.

import type { SyncStatusDto_Serialize } from '../bindings';

export function syncStatus(
  overrides: Partial<SyncStatusDto_Serialize> = {},
): SyncStatusDto_Serialize {
  return {
    provider_id: 'provider-1',
    connectivity: 'online',
    syncing: false,
    last_synced_at: '1700000000',
    tip_block_height: '100',
    mirrored_count: '10',
    cycle_progress: '0',
    backfill_complete: true,
    ...overrides,
  };
}
