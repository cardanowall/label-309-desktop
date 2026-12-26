// What the check of a record found: the outcome in plain words, when it was published and
// by whom, and for every content of it whether it was compared, and if not, why.

import { CircleAlert, CircleCheck, CircleDashed, type LucideIcon } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { Outcome, type OutcomeTone } from './outcome';
import { TestNetworkNote } from './test-network-note';
import type {
  ContentAnswerDto,
  ContentStateDto,
  SignatureAnswerDto_Serialize,
  VerifyIssueDto,
  VerifyVerdictDto,
} from '../../bindings';
import { blockTimeSeconds, formatBlockTime } from '../../lib/block-time';
import { cn } from '../../lib/cn';
import { formatBytes } from '../../lib/format-bytes';
import { toIcuSelectKey } from '../../lib/icu-select';
import {
  isOnlyACopy,
  issueTitle,
  verifiedSigner,
  verifyAnswerSentences,
  verifyAnswerTitle,
  type VerifyAnswer,
} from '../../lib/verify-answer';
import { DetailSection, Fact, Facts, PlainField } from '../detail';
import { DepthState } from '../row-state';
import { SignerName } from '../signer-name';
import { TxValue } from '../tx-ref';
import { CopyField } from '../ui/copy-field';
import { Disclosure } from '../ui/disclosure';

const TONES: Record<VerifyVerdictDto, OutcomeTone> = {
  valid: 'good',
  pending: 'waiting',
  unverifiable: 'unknown',
  failed: 'bad',
};

const NOT_COMPARED = { icon: CircleDashed, tone: 'text-muted-foreground' };

const MARKS: Partial<Record<ContentStateDto, { icon: LucideIcon; tone: string }>> = {
  matches: { icon: CircleCheck, tone: 'text-success-text' },
  mismatch: { icon: CircleAlert, tone: 'text-destructive-text' },
  'wrong-copy': { icon: CircleAlert, tone: 'text-warning-text' },
};

function useContentLabel(contents: readonly ContentAnswerDto[]): (c: ContentAnswerDto) => string {
  const t = useTranslations('verify');
  return ({ kind, index }) => {
    const isOnly = contents.filter((one) => one.kind === kind).length === 1;
    return t('contentLabel', { kind: isOnly ? `${kind}Only` : kind, n: index + 1 });
  };
}

function Contents({
  contents,
}: {
  readonly contents: readonly ContentAnswerDto[];
}): ReactElement | null {
  const t = useTranslations('verify');
  const labelOf = useContentLabel(contents);
  if (contents.length === 0) return null;
  return (
    <DetailSection heading={t('itemsHeading')} testId="verify-contents">
      <ul className="flex flex-col divide-y divide-border/60">
        {contents.map((content) => {
          const { kind, index, state } = content;
          const { icon: Icon, tone } = MARKS[state] ?? NOT_COMPARED;
          return (
            <li
              key={`${kind}-${index}`}
              data-testid={`verify-content-${kind}-${index}`}
              data-state={state}
              className="flex items-start gap-2.5 py-2 first:pt-0 last:pb-0"
            >
              <Icon size={16} aria-hidden="true" className={cn('mt-0.5 shrink-0', tone)} />
              <div className="flex min-w-0 flex-col">
                <span className="text-sm text-foreground">{labelOf(content)}</span>
                <span className="text-xs text-muted-foreground">
                  {t('contentState', { state: toIcuSelectKey(state) })}
                </span>
              </div>
            </li>
          );
        })}
      </ul>
    </DetailSection>
  );
}

function Signer({ answer }: { readonly answer: VerifyAnswer }): ReactElement {
  const t = useTranslations('verify');
  const key = verifiedSigner(answer);
  if (key === null) {
    return (
      <span>{t(answer.signed === 'unsigned' ? 'factUnsigned' : 'factSignatureNotVerified')}</span>
    );
  }
  return <SignerName signerKey={key} testId="verify-signer" />;
}

export function RecordReport({
  answer,
  isOther,
}: {
  readonly answer: VerifyAnswer;
  // Whether it is another record than the one the check was asked for.
  readonly isOther: boolean;
}): ReactElement {
  const t = useTranslations('verify');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  return (
    <section
      className="flex flex-col gap-5"
      data-testid="verify-report"
      data-verdict={answer.verdict}
    >
      {isOther ? (
        <p
          role="alert"
          data-testid="verify-other-record"
          className="rounded-lg border border-destructive/40 bg-destructive/8 p-3 text-sm text-destructive-text"
        >
          {t('otherThanShown', { source: answer.online ? 'online' : 'offline' })}
        </p>
      ) : null}
      <Outcome
        tone={isOnlyACopy(answer) ? 'unknown' : TONES[answer.verdict]}
        title={verifyAnswerTitle(t, answer)}
        testId="verify-answer"
        data={{
          'data-verdict': answer.verdict,
          'data-signed': answer.signed ?? undefined,
          'data-reason': answer.reason ?? undefined,
        }}
      >
        {verifyAnswerSentences(t, answer).map((sentence) => (
          <p key={sentence}>{sentence}</p>
        ))}
      </Outcome>
      <TestNetworkNote network={answer.network} />
      <Facts>
        {blockTimeSeconds(answer.block_time) === null ? null : (
          <Fact label={t('factPublished')} testId="verify-fact-published">
            {formatBlockTime(answer.block_time, locale)}
            {answer.confirmations === null ? null : (
              <DepthState confirmations={String(answer.confirmations)} always />
            )}
          </Fact>
        )}
        {answer.signed === null ? null : (
          <Fact label={tRecord('signatureLabel')} testId="verify-fact-signed">
            <Signer answer={answer} />
          </Fact>
        )}
        {/* The form may be about another one by now. */}
        <Fact label={tRecord('fieldTx')}>
          <TxValue txHash={answer.tx_hash} network={answer.network} testId="verify-answer-tx" />
        </Fact>
      </Facts>
      <Contents contents={answer.contents} />
      {/* Who says when. Without a time nobody does. */}
      {answer.block_time === null ? null : (
        <p role="note" className="text-sm text-muted-foreground" data-testid="verify-time-note">
          {t(answer.online ? 'onlineNote' : 'offlineNote')}
        </p>
      )}
    </section>
  );
}

// ---- The technical side ----

function Issue({ issue, n }: { readonly issue: VerifyIssueDto; readonly n: number }): ReactElement {
  const t = useTranslations('verify');
  return (
    <li
      data-testid={`verify-issue-${n}`}
      data-severity={issue.severity}
      data-raw-code={issue.code}
      className="flex flex-col text-xs"
    >
      <span className={issue.severity === 'error' ? 'text-destructive-text' : 'text-foreground'}>
        {issueTitle(t, issue)}
      </span>
      <span className="font-mono break-words text-muted-foreground">
        {issue.path.length === 0 ? issue.code : `${issue.code} · ${issue.path}`}
      </span>
      {/* What the verifier itself says of it, which is always in English. */}
      <span lang="en" className="break-words text-muted-foreground">
        {issue.message}
      </span>
    </li>
  );
}

function Signature({
  signature,
  n,
}: {
  readonly signature: SignatureAnswerDto_Serialize;
  readonly n: number;
}): ReactElement {
  const t = useTranslations('verify');
  const tRecord = useTranslations('recordDetail');
  const { verdict, signer_pub: key, key_source: source } = signature;
  return (
    <li
      data-testid={`verify-signature-${n}`}
      data-signature-verdict={verdict}
      className="flex flex-col gap-1 text-xs"
    >
      <span className={verdict === 'valid' ? 'text-success-text' : 'text-muted-foreground'}>
        {t('sigVerdict', { verdict, via: source ?? 'none' })}
      </span>
      {key === null ? null : (
        <CopyField
          label={tRecord('signatureField')}
          value={key}
          testId={`verify-signature-${n}-key`}
        />
      )}
    </li>
  );
}

// Who said when the transaction was published, and what else was asked over the network.
function Requests({ answer }: { readonly answer: VerifyAnswer }): ReactElement | null {
  const t = useTranslations('verify');
  const locale = useLocale();
  if (answer.requests.length === 0) return null;
  return (
    <>
      {answer.chain_sources.length === 0 ? null : (
        <DetailSection heading={t('sourcesHeading')} testId="verify-chain-sources">
          <ul className="flex flex-col gap-2 text-xs">
            {answer.chain_sources.map((source, n) => (
              <li key={n} className="flex flex-col">
                <span className="font-mono break-all text-foreground">{source.url}</span>
                <span className="text-muted-foreground">
                  {t('sourceSays', {
                    time: formatBlockTime(source.block_time, locale),
                    count: Number(source.confirmations),
                    compact: Number(source.confirmations).toLocaleString(locale),
                  })}
                </span>
              </li>
            ))}
          </ul>
        </DetailSection>
      )}
      <DetailSection heading={t('requestsHeading')} testId="verify-requests">
        <ul className="flex flex-col gap-2 text-xs">
          {answer.requests.map((request, n) => (
            <li key={n} className="flex flex-col">
              <span className="font-mono break-all text-foreground">{request.url}</span>
              <span className="text-muted-foreground">
                {request.status === null
                  ? t('requestFailed')
                  : `HTTP ${request.status} · ${formatBytes(request.bytes, locale)}`}
              </span>
            </li>
          ))}
        </ul>
      </DetailSection>
    </>
  );
}

export function RecordReportTechnics({ answer }: { readonly answer: VerifyAnswer }): ReactElement {
  const t = useTranslations('verify');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const labelOf = useContentLabel(answer.contents);
  const seconds = blockTimeSeconds(answer.block_time);
  return (
    <Disclosure label={tRecord('technical')} testId="verify-technical">
      <div className="flex flex-col gap-1">
        <PlainField label={t('networkLabel')} testId="verify-network">
          {answer.network}
        </PlainField>
        {answer.confirmations === null ? null : (
          <PlainField label={tRecord('fieldConfirmations')} testId="verify-confirmations">
            {t('confirmationsOf', {
              count: answer.confirmations.toLocaleString(locale),
              needed: answer.confirmations_needed.toLocaleString(locale),
            })}
          </PlainField>
        )}
        {seconds === null ? null : (
          <PlainField label={tRecord('fieldTime')} testId="verify-block-time">
            {`${new Date(seconds * 1000).toISOString().slice(0, 19).replace('T', ' ')} UTC`}
          </PlainField>
        )}
        {answer.block_slot === null ? null : (
          <PlainField label={t('blockSlotLabel')} testId="verify-block-slot">
            {answer.block_slot}
          </PlainField>
        )}
      </div>
      {answer.contents.map((content) => (
        <DetailSection
          key={`${content.kind}-${content.index}`}
          heading={labelOf(content)}
          testId={`verify-hashes-${content.kind}-${content.index}`}
        >
          <div className="flex flex-col gap-1">
            {content.hashes.map(({ alg, digest_hex: digest }) => (
              <CopyField
                key={alg}
                label={alg}
                value={digest}
                testId={`verify-hash-${content.kind}-${content.index}-${alg}`}
              />
            ))}
          </div>
        </DetailSection>
      ))}
      {answer.signatures.length === 0 ? null : (
        <DetailSection heading={tRecord('signaturesHeading')} testId="verify-signatures">
          <ul className="flex flex-col gap-2">
            {answer.signatures.map((signature, n) => (
              <Signature key={n} signature={signature} n={n} />
            ))}
          </ul>
        </DetailSection>
      )}
      {answer.issues.length === 0 ? null : (
        <DetailSection heading={t('issuesHeading')} testId="verify-issues">
          <ul className="flex flex-col gap-2">
            {answer.issues.map((issue, n) => (
              <Issue key={n} issue={issue} n={n} />
            ))}
          </ul>
        </DetailSection>
      )}
      <Requests answer={answer} />
    </Disclosure>
  );
}
