import { createTranslator } from 'use-intl/core';
import { describe, expect, it } from 'vitest';

import {
  contentSummary,
  issueTitle,
  verifiedSigner,
  verifyAnswerSentences,
  verifyAnswerTitle,
  type VerifyTranslator,
} from './verify-answer';
import type { ContentAnswerDto, ContentStateDto, VerifyReasonDto } from '../bindings';
import { ALL_LOCALE_MESSAGES } from '../messages/_test-helpers';
import { contentAnswer, verifyAnswer } from '../test-support/verify-answer';

function contents(...states: ContentStateDto[]): ContentAnswerDto[] {
  return states.map((state, index) => contentAnswer({ index, state }));
}

const TRANSLATORS = ALL_LOCALE_MESSAGES.map(([locale, messages]) => {
  const t = createTranslator({ locale, messages, namespace: 'verify' });
  return [locale, t as unknown as VerifyTranslator] as const;
});

// Every member of a closed token union, checked against the union by the compiler.
const STATES = Object.keys({
  matches: true,
  mismatch: true,
  sealed: true,
  'no-copy': true,
  'not-final': true,
  offline: true,
  'too-large': true,
  'wrong-copy': true,
  'other-storage': true,
  unavailable: true,
} satisfies Record<ContentStateDto, true>) as ContentStateDto[];

const FAILED: VerifyReasonDto[] = ['content-mismatch', 'signature-invalid', 'no-record'];
const UNVERIFIABLE: VerifyReasonDto[] = [
  'tx-not-found',
  'explorers-unreachable',
  'explorers-untrustworthy',
  'content-unavailable',
];

describe('contentSummary', () => {
  it('claims a match of the whole only when everything was compared', () => {
    expect(contentSummary(contents('matches', 'matches'))).toBe('all');
    for (const other of STATES.filter((s) => s !== 'matches')) {
      expect(contentSummary(contents('matches', other))).toBe('some');
    }
  });

  it('names a cause only when it is the cause for every entry', () => {
    expect(contentSummary(contents('sealed', 'sealed'))).toBe('sealed');
    expect(contentSummary(contents('no-copy'))).toBe('no-copy');
    expect(contentSummary(contents('offline'))).toBe('offline');
    expect(contentSummary(contents('sealed', 'no-copy'))).toBe('not-compared');
    expect(contentSummary(contents('unavailable'))).toBe('not-compared');
  });

  it('has nothing to say about a record without content', () => {
    expect(contentSummary([])).toBeNull();
  });
});

describe.each(TRANSLATORS)('the words in %s', (_locale, t) => {
  const distinct = (texts: string[]) => new Set(texts).size === texts.length;

  it('tell every reason apart', () => {
    const failed = FAILED.map((reason) =>
      verifyAnswerSentences(t, verifyAnswer({ verdict: 'failed', reason })).join(),
    );
    const unverifiable = UNVERIFIABLE.map((reason) =>
      verifyAnswerSentences(t, verifyAnswer({ verdict: 'unverifiable', reason })).join(),
    );
    const unknown = verifyAnswerSentences(t, verifyAnswer({ verdict: 'unverifiable' })).join();
    expect(distinct([...failed, ...unverifiable, unknown])).toBe(true);
  });

  it('tell every summary of the content apart', () => {
    const kinds = [
      contents('matches', 'matches'),
      contents('matches', 'sealed'),
      contents('sealed', 'sealed'),
      contents('no-copy', 'no-copy'),
      contents('offline', 'offline'),
      contents('unavailable', 'unavailable'),
    ];
    const answers = kinds.map((c) =>
      verifyAnswerSentences(t, verifyAnswer({ contents: c })).join(),
    );
    expect(distinct(answers)).toBe(true);
  });
});

describe('verifyAnswerSentences', () => {
  const t = TRANSLATORS.find(([locale]) => locale === 'en')![1];

  it('says how much of the content was compared', () => {
    const answer = verifyAnswer({ contents: contents('matches', 'sealed', 'sealed') });
    expect(verifyAnswerSentences(t, answer).join()).toMatch(/\b1\b.*\b3\b/);
  });

  it('leaves a single content to its own line', () => {
    expect(verifyAnswerSentences(t, verifyAnswer({ contents: contents('sealed') }))).toEqual([]);
  });

  it('names the finding that broke the record, in the language of the app', () => {
    const issue = {
      code: 'SCHEMA_UNKNOWN_FIELD',
      severity: 'error',
      message: 'field x',
      path: '',
    } as const;
    const answer = verifyAnswer({
      verdict: 'failed',
      reason: 'record-invalid',
      blocking_issue: issue,
    });
    for (const [, of] of TRANSLATORS) {
      const said = verifyAnswerSentences(of, answer).join();
      expect(said).toContain(issueTitle(of, issue));
      expect(said).not.toContain('field x');
    }
  });
});

describe('verifyAnswerTitle', () => {
  const t = TRANSLATORS.find(([locale]) => locale === 'en')![1];
  const title = (answer: Parameters<typeof verifyAnswer>[0]) =>
    verifyAnswerTitle(t, verifyAnswer(answer));

  it('tells a record checked in part from one that could not be checked', () => {
    const partly = title({ verdict: 'unverifiable', reason: 'content-unavailable' });
    const unknown = title({ verdict: 'unverifiable', reason: 'tx-not-found' });
    expect(new Set([partly, unknown, title({}), title({ verdict: 'failed' })]).size).toBe(4);
  });

  it('says nothing of the proof when only the copy was checked', () => {
    for (const verdict of ['valid', 'pending', 'failed'] as const) {
      const of = [false, true].map((online) => title({ verdict, online }));
      expect(new Set(of).size).toBe(2);
    }
  });
});

describe('issueTitle', () => {
  const t = TRANSLATORS.find(([locale]) => locale === 'en')![1];
  const title = (code: string) =>
    issueTitle(t, { code, severity: 'error', message: 'raw', path: '' });

  it('does not call a list that could not be downloaded a wrong one', () => {
    expect(title('MERKLE_LEAVES_UNAVAILABLE')).not.toBe(title('MERKLE_ROOT_MISMATCH'));
  });

  it('tells what the app does not know from what is wrong, also in a finding new to it', () => {
    expect(title('SCHEMA_TYPE_MISMATCH')).toBe(title('SOMETHING_NEW'));
    expect(title('constructor')).toBe(title('SOMETHING_NEW'));
    expect(title('UNSUPPORTED_HASH_ALG')).toBe(title('ENC_UNSUPPORTED'));
    expect(title('UNSUPPORTED_HASH_ALG')).not.toBe(title('SOMETHING_NEW'));
    expect(title('SOMETHING_NEW')).not.toBe('raw');
  });
});

describe('verifiedSigner', () => {
  it('names a signer only for a signature that verifies', () => {
    const pub = 'cd'.repeat(32);
    const invalid = { verdict: 'invalid', signer_pub: null, key_source: null } as const;
    const valid = { verdict: 'valid', signer_pub: pub, key_source: 'record' } as const;
    expect(verifiedSigner(verifyAnswer({ signatures: [invalid] }))).toBeNull();
    expect(verifiedSigner(verifyAnswer({ signatures: [invalid, valid] }))).toBe(pub);
  });
});
