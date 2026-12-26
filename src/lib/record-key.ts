// Which record the user means, for a command about it.

import type { RecordKey } from '../bindings';

// The key of a record, from a row of a list or from what a pane shows of it.
export function recordKeyOf({ tx_hash, sha256 }: RecordKey): RecordKey {
  return { tx_hash, sha256 };
}
