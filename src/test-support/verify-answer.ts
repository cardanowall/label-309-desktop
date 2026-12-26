// Answers of the core to a check, to start a test from.

import type { CertificateEntryDto_Serialize, ContentAnswerDto } from '../bindings';
import type { VerifyAnswer } from '../lib/verify-answer';
import type { CertificateAnswer } from '../stores/verify-store';

// A valid, final, unsigned record that was checked online and names no content.
export function verifyAnswer(overrides: Partial<VerifyAnswer> = {}): VerifyAnswer {
  return {
    tx_hash: 'ab'.repeat(32),
    record_sha256: 'cc'.repeat(32),
    online: true,
    verdict: 'valid',
    reason: null,
    blocking_issue: null,
    signed: 'unsigned',
    contents: [],
    signatures: [],
    issues: [],
    chain_sources: [],
    requests: [],
    block_time: '1700000000',
    block_slot: '1',
    confirmations: 100,
    confirmations_needed: 15,
    network: 'mainnet',
    ...overrides,
  };
}

// A content of it that was compared. Its hashes are of no file of a test.
export function contentAnswer(overrides: Partial<ContentAnswerDto> = {}): ContentAnswerDto {
  return {
    kind: 'file',
    index: 0,
    state: 'matches',
    hashes: [{ alg: 'sha2-256', digest_hex: '0f'.repeat(32) }],
    ...overrides,
  };
}

// A certificate for one hash whose list was found on the chain.
export function certificateAnswer(overrides: Partial<CertificateAnswer> = {}): CertificateAnswer {
  return {
    state: 'confirmed',
    reason: null,
    entries: [certificateEntry()],
    list_size: '5',
    root_hex: 'cc'.repeat(32),
    tx_hash: 'cd'.repeat(32),
    network: 'mainnet',
    block_time: '1700000000',
    confirmations: 100,
    ...overrides,
  };
}

export function certificateEntry(
  overrides: Partial<CertificateEntryDto_Serialize> = {},
): CertificateEntryDto_Serialize {
  return {
    hash_hex: '0f'.repeat(32),
    hash_alg: 'sha2-256',
    label: null,
    is_proven: true,
    ...overrides,
  };
}
