// What the pane beside the list of Sent shows of a record that was published.

import { CircleAlert, CircleCheck } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { SentState, sentIcon, useSentTitle } from './sent-row';
import type { IpcErrorCode, RecordDetailDto_Serialize, SentDto_Serialize } from '../../bindings';
import type { IdentityName } from '../../hooks/use-names';
import { formatBlockTime } from '../../lib/block-time';
import { CertificateBuildDialog } from '../certificate-build-dialog';
import { DetailBody, DetailHeader, DetailSection, Fact, Facts } from '../detail';
import { Fingerprint } from '../fingerprint';
import { RecordFiles, RecordIcon, RecordTechnics, SignatureVerdictOf } from '../record-detail';
import { RecordItemAction } from '../record-item-action';
import { OpenInBrowser } from '../tx-ref';
import { Button } from '../ui/button';
import { CopyField } from '../ui/copy-field';

// What kept the comparison from an answer. It says nothing about the record.
const NO_ANSWER = {
  'not-confirmed-yet': 'chainNotConfirmed',
  'no-local-bytes': 'chainNoBytes',
  'tx-not-found': 'chainNotFound',
} as const;

function noAnswerKey(
  code: IpcErrorCode,
): (typeof NO_ANSWER)[keyof typeof NO_ANSWER] | 'chainUnavailable' {
  return code in NO_ANSWER ? NO_ANSWER[code as keyof typeof NO_ANSWER] : 'chainUnavailable';
}

// Whether the bytes on the chain, as a public explorer gives them, are those that were
// published from here. No gateway has a say in it, and until it is known the record is
// never called good.
function ComparedWithChain({
  row,
  comparison,
  onCompare,
}: {
  readonly row: SentDto_Serialize;
  readonly comparison: 'running' | IpcErrorCode | null;
  readonly onCompare: () => void;
}): ReactElement | null {
  const t = useTranslations('sent');
  // One without a transaction has nothing to be compared with yet.
  if (row.tx_hash === null) return null;
  const verdict =
    row.chain_verified === null ? 'unknown' : row.chain_verified ? 'same' : 'different';
  const isRunning = comparison === 'running';
  return (
    <div
      data-testid="sent-compared"
      data-verdict={verdict}
      className="flex flex-col items-start gap-2 text-sm"
    >
      {verdict === 'same' ? (
        <p className="flex items-start gap-2 text-success-text">
          <CircleCheck size={16} aria-hidden="true" className="mt-0.5 shrink-0" />
          {t('chainVerified')}
        </p>
      ) : verdict === 'different' ? (
        <p
          role="alert"
          className="flex items-start gap-2 self-stretch rounded-lg border border-destructive/40 bg-destructive/8 p-3 text-destructive-text"
        >
          <CircleAlert size={16} aria-hidden="true" className="mt-0.5 shrink-0" />
          {t('chainMismatch')}
        </p>
      ) : (
        <>
          <p role="status" className="text-muted-foreground" data-testid="sent-not-compared">
            {t(
              isRunning
                ? 'verifyingChain'
                : comparison === null
                  ? 'chainUnchecked'
                  : noAnswerKey(comparison),
            )}
          </p>
          {comparison === 'no-local-bytes' ? null : (
            <Button
              variant="outline"
              size="sm"
              onClick={onCompare}
              disabled={isRunning}
              data-testid="sent-compare"
            >
              {t('verifyChain')}
            </Button>
          )}
        </>
      )}
    </div>
  );
}

export function SentDetail({
  row,
  from,
  record,
  recordProblem,
  comparison,
  onCompare,
}: {
  readonly row: SentDto_Serialize;
  // The identity that published it, or null when it is not in the vault any more.
  readonly from: IdentityName | null;
  // Null while the gateway does not have it: it is there only after its block was read.
  readonly record: RecordDetailDto_Serialize | null;
  // Why it is not shown: it could not be read, or it is not the one that was published.
  readonly recordProblem: 'failed' | 'other' | null;
  readonly comparison: 'running' | IpcErrorCode | null;
  readonly onCompare: () => void;
}): ReactElement {
  const t = useTranslations('sent');
  const tRecord = useTranslations('recordDetail');
  const tChrome = useTranslations('chrome');
  const locale = useLocale();
  const titleOf = useSentTitle();
  const isLocal = row.source === 'local';
  const full = record?.full ?? null;
  const { poe_id: poeId } = row;

  return (
    <DetailBody
      testId="sent-detail"
      data={{ 'data-row-key': row.row_id, 'data-source': row.source }}
    >
      <DetailHeader
        picture={<RecordIcon icon={sentIcon(row)} />}
        title={titleOf(row)}
        subtitle={formatBlockTime(row.sent_at, locale)}
        state={<SentState row={row} />}
      />

      {row.status !== 'failed' ? null : row.chain_verified === true ? (
        <p role="note" data-testid="sent-failed-but-there" className="text-sm text-foreground">
          {t('failedButOnChain')}
        </p>
      ) : (
        <p
          role="alert"
          data-testid="sent-failure"
          className="rounded-lg border border-destructive/40 bg-destructive/8 p-3 text-sm text-destructive-text"
        >
          {t('failedBody')}
          {isLocal ? <span className="mt-1 block">{t('failedMoney')}</span> : null}
        </p>
      )}
      {isLocal ? (
        <ComparedWithChain row={row} comparison={comparison} onCompare={onCompare} />
      ) : (
        <p className="text-sm text-muted-foreground" data-testid="sent-found-note">
          {t('foundNote')}
        </p>
      )}

      {recordProblem === null ? null : (
        <p role="alert" data-testid="sent-record-error" className="text-sm text-destructive-text">
          {recordProblem === 'other' ? t('otherRecord') : tChrome('recordFailed')}
        </p>
      )}

      {full === null ? null : (
        <RecordFiles
          record={full}
          renderAction={(item) => (
            <RecordItemAction item={item} context="sent" record={full.record} />
          )}
          batchAction={(batch) =>
            isLocal && poeId !== null ? (
              <CertificateBuildDialog poeId={poeId} treeSize={Number(batch.leaf_count)} />
            ) : null
          }
        />
      )}

      <Facts>
        {from === null ? null : (
          <Fact label={t('fromLabel')} testId="sent-from">
            <span className="flex items-center gap-2">
              <Fingerprint value={from.key} size={20} className="shrink-0" decorative />
              <span className="truncate">{from.name}</span>
            </span>
          </Fact>
        )}
        {row.recipient_count > 0 ? (
          <Fact label={t('recipientsLabel')} testId="sent-recipients">
            {row.contacts.length > 0 ? row.contacts.join(', ') : null}
            {row.contacts.length > 0 && row.recipient_count > row.contacts.length ? ' · ' : null}
            {row.recipient_count > row.contacts.length
              ? t('recipientCount', { n: row.recipient_count })
              : null}
          </Fact>
        ) : null}
        {full === null ? null : (
          <Fact label={tRecord('signatureLabel')}>
            <SignatureVerdictOf signatures={full.signatures} />
          </Fact>
        )}
        {row.block_time === null ? null : (
          <Fact label={tRecord('fieldTime')} testId="sent-block-time">
            {formatBlockTime(row.block_time, locale)}
          </Fact>
        )}
      </Facts>

      <RecordTechnics record={record}>
        {isLocal ? (
          <DetailSection heading={t('publicationHeading')} testId="sent-technics">
            <div className="flex flex-col gap-1">
              {full === null && row.tx_hash !== null ? (
                <CopyField label={tRecord('fieldTx')} value={row.tx_hash} testId="sent-tx">
                  <OpenInBrowser txHash={row.tx_hash} network={row.network} testId="sent-tx" />
                </CopyField>
              ) : null}
              {poeId === null ? null : (
                <CopyField label={t('poeIdLabel')} value={poeId} testId="sent-poe-id" />
              )}
              {row.record_sha256 === null ? null : (
                <CopyField
                  label={t('recordHashLabel')}
                  value={row.record_sha256}
                  testId="sent-record-hash"
                />
              )}
              {row.failure_code === null ? null : (
                <CopyField
                  label={t('codeLabel')}
                  value={row.failure_code}
                  testId="sent-failure-code"
                />
              )}
              {row.chain_mismatch === null ? null : (
                <CopyField
                  label={t('codeLabel')}
                  value={row.chain_mismatch}
                  testId="sent-mismatch-reason"
                />
              )}
            </div>
          </DetailSection>
        ) : null}
      </RecordTechnics>
    </DetailBody>
  );
}
