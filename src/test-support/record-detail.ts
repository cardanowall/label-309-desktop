// Everything a detail pane shows of a record, as the core gives it.

import type { RecordDetailDto_Serialize, RecordDetailFullDto_Serialize } from '../bindings';

// The record whose bytes say `full`. It replaces no other, and none replaces it.
export function recordDetail(full: RecordDetailFullDto_Serialize): RecordDetailDto_Serialize {
  const { tx_hash, sha256, block_height, block_time, num_confirmations } = full.record;
  const signer_ed25519 = full.signatures[0]?.signer_ed25519 ?? null;
  return {
    summary: {
      mirror_seq: '7',
      tx_hash,
      sha256,
      network: 'mainnet',
      block_height,
      block_time,
      has_enc: full.items.some((item) => item.envelope !== null),
      item_count: full.items.length,
      signer_ed25519,
      num_confirmations,
    },
    full,
    graph: {
      center: {
        tx_hash,
        block_height,
        num_confirmations,
        signer_ed25519,
        shared_signers: [],
        present: true,
      },
      predecessor: null,
      successors: [],
      more_successors: false,
    },
  };
}
