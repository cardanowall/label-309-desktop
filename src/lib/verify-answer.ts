// The words for what one run of the public verifier found.
//
// The core decides what a run established and hands over closed tokens
// (`VerifyAnswerDto`). This module turns them into the active locale's sentences, in
// one place, so the Verify screen and the Explorer say the same thing about the same
// record. Every sentence is a whole message of the `verify` catalog: grammar differs
// between languages, so nothing here joins clauses.

import type { useTranslations } from 'use-intl';

import { toIcuSelectKey } from './icu-select';
import type { ContentAnswerDto, VerifyAnswerDto_Serialize, VerifyIssueDto } from '../bindings';

export type VerifyAnswer = VerifyAnswerDto_Serialize;

export type VerifyTranslator = ReturnType<typeof useTranslations<'verify'>>;

// The key of the first verified signature, or null when there is none.
export function verifiedSigner(answer: VerifyAnswer): string | null {
  return answer.signatures.find((s) => s.verdict === 'valid')?.signer_pub ?? null;
}

export type ContentSummaryKind =
  | 'all'
  | 'some'
  | 'sealed'
  | 'no-copy'
  | 'offline'
  // Nothing was compared, for a cause of its own per entry or a cause that only the
  // entry itself can explain.
  | 'not-compared';

// What can be said about the content as a whole. "All" is claimed only when every
// entry was compared. Null when the record names no content.
export function contentSummary(contents: readonly ContentAnswerDto[]): ContentSummaryKind | null {
  const states = new Set(contents.map((c) => c.state));
  if (states.size === 0) return null;
  if (states.has('matches')) return states.size === 1 ? 'all' : 'some';
  const [only] = states;
  return states.size === 1 && (only === 'sealed' || only === 'no-copy' || only === 'offline')
    ? only
    : 'not-compared';
}

// The findings that have a title of their own.
const ISSUE_TITLES = {
  SCHEMA_MISSING_REQUIRED: 'issueMissingRequired',
  SCHEMA_EMPTY_RECORD: 'issueMissingRequired',
  MALFORMED_CBOR: 'issueMalformedRecord',
  HASH_DIGEST_LENGTH_MISMATCH: 'issueMissingHash',
  EXTENSION_UNSUPPORTED_CRITICAL: 'issueUnknownCriticalExtension',
  MERKLE_ROOT_MISMATCH: 'issueBadMerkle',
  MERKLE_LEAVES_UNAVAILABLE: 'issueListUnavailable',
  MALFORMED_SIG_COSE_SIGN1: 'issueMalformedSignature',
  SIGNATURE_INVALID: 'issueSignatureInvalid',
  WALLET_ADDRESS_MISMATCH: 'issueSignatureInvalid',
  SIGNATURE_UNSUPPORTED: 'issueSignatureUnsupported',
  SIGNER_KEY_UNRESOLVED: 'issueSignerUnresolved',
  INSUFFICIENT_CONFIRMATIONS: 'issueInsufficientConfirmations',
  METADATA_NOT_FOUND: 'issueNoRecord',
  TX_NOT_FOUND: 'issueTxNotFound',
  PROVIDER_UNAVAILABLE: 'issueExplorersUnreachable',
  TX_INTEGRITY_MISMATCH: 'issueExplorersUntrustworthy',
  CONTENT_UNAVAILABLE: 'issueContentUnavailable',
  CONTENT_FETCH_LIMIT_EXCEEDED: 'issueContentTooLarge',
  URI_FETCH_FAILED: 'issueContentUnavailable',
  URI_INTEGRITY_MISMATCH: 'issueContentMismatch',
  URI_PROVIDER_INTEGRITY_MISMATCH: 'issueWrongCopy',
  URI_TARGET_FORBIDDEN: 'issueOtherStorage',
  SIG_PRIVATE_KEY_LEAKED: 'issueKeyLeaked',
  SCHEMA_MERKLE_LEAVES_MALFORMED: 'issueBadMerkle',
  SCHEMA_MERKLE_LEAF_COUNT_MISMATCH: 'issueBadMerkle',
} as const;

export function issueTitle(t: VerifyTranslator, issue: VerifyIssueDto | null): string {
  if (issue === null) return t('reasonUnknown');
  if (Object.hasOwn(ISSUE_TITLES, issue.code)) {
    return t(ISSUE_TITLES[issue.code as keyof typeof ISSUE_TITLES]);
  }
  // Of any other: whether the record is at fault, or the app does not know enough.
  return t(issue.code.includes('UNSUPPORTED') ? 'issueUnsupported' : 'issueOther');
}

// What the check came to, in a few words.
export function verifyAnswerTitle(t: VerifyTranslator, answer: VerifyAnswer): string {
  const { verdict, reason } = answer;
  if (isOnlyACopy(answer)) return t('verdictTitle', { verdict: 'copy' });
  // Nor is the proof anything else than valid because of the copy.
  if (!answer.online && verdict === 'failed') return t('verdictTitle', { verdict: 'copyFailed' });
  if (!answer.online && verdict === 'pending') return t('verdictTitle', { verdict: 'copyPending' });
  // The record holds, and only its content was not compared as a whole.
  const isPartly = verdict === 'unverifiable' && reason === 'content-unavailable';
  return t('verdictTitle', { verdict: isPartly ? 'partly' : verdict });
}

// Whether what was found holds for the copy on this device only: nobody has looked for it
// on the chain, so nothing is proven.
export function isOnlyACopy({ online, verdict }: VerifyAnswer): boolean {
  return !online && verdict === 'valid';
}

// What there is to add to the title, in whole sentences.
export function verifyAnswerSentences(t: VerifyTranslator, answer: VerifyAnswer): string[] {
  const reason = toIcuSelectKey(answer.reason ?? 'unknown');
  switch (answer.verdict) {
    case 'valid': {
      const kind = contentSummary(answer.contents);
      // Of a single content its own line says it all.
      if (kind === null || answer.contents.length === 1) return [];
      const matched = answer.contents.filter((c) => c.state === 'matches').length;
      return [
        t('contentSummary', {
          kind: toIcuSelectKey(kind),
          matched,
          total: answer.contents.length,
        }),
      ];
    }
    case 'pending':
      return [
        t('answerPending', {
          confirmations: answer.confirmations ?? 0,
          needed: answer.confirmations_needed,
        }),
      ];
    case 'failed':
      return [t('answerFailed', { reason, detail: issueTitle(t, answer.blocking_issue) })];
    case 'unverifiable':
      return [t('answerUnverifiable', { reason })];
  }
}
