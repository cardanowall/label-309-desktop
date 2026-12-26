// Checking a record by its transaction: the form, what was found, and the files of the
// user's own compared with it.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { OwnFiles, type Evidence } from './own-files';
import { NoOutcome } from './outcome';
import { RecordReport, RecordReportTechnics } from './record-report';
import type { VerifyAnswer } from '../../lib/verify-answer';
import { transactionIn } from '../../lib/tx-hash';
import { useVerifyStore } from '../../stores/verify-store';
import { DownloadStatus } from '../download-status';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SegmentedControl, SegmentedControlItem } from '../ui/segmented-control';

function Form(): ReactElement {
  const t = useTranslations('verify');
  const tRecord = useTranslations('recordDetail');
  const { tx, setTx, network, online, setOnline, checkRecord } = useVerifyStore();
  const isRunning = useVerifyStore((s) => s.record?.status === 'running');
  const meant = transactionIn(tx);
  const isInvalid = meant === null && tx.trim().length > 0;
  return (
    <form
      className="flex flex-col gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        if (meant === null || isRunning) return;
        void checkRecord(meant.hash, meant.network ?? network, online);
      }}
    >
      <label className="flex flex-col gap-1.5 text-sm">
        <span className="font-medium text-foreground">{tRecord('fieldTx')}</span>
        <span className="flex gap-2">
          <Input
            type="text"
            autoComplete="off"
            spellCheck={false}
            value={tx}
            onChange={(event) => setTx(event.target.value)}
            placeholder={t('txPlaceholder')}
            aria-invalid={isInvalid}
            aria-describedby={isInvalid ? 'verify-tx-invalid' : undefined}
            data-testid="verify-tx-input"
            className="font-mono placeholder:font-sans"
          />
          <Button
            type="submit"
            disabled={meant === null || isRunning}
            data-testid="verify-submit"
            className="shrink-0"
          >
            {t('submit')}
          </Button>
        </span>
      </label>
      {isInvalid ? (
        <p
          id="verify-tx-invalid"
          role="alert"
          data-testid="verify-tx-invalid"
          className="text-sm text-destructive-text"
        >
          {t('txInvalid')}
        </p>
      ) : null}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
        <SegmentedControl
          value={online ? 'online' : 'offline'}
          onValueChange={(source) => setOnline(source === 'online')}
          aria-label={t('sourceLabel')}
          className="w-auto shrink-0"
        >
          <SegmentedControlItem value="online" data-testid="verify-mode-online" className="px-3">
            {t('sourceOnline')}
          </SegmentedControlItem>
          <SegmentedControlItem value="offline" data-testid="verify-mode-offline" className="px-3">
            {t('sourceOffline')}
          </SegmentedControlItem>
        </SegmentedControl>
        <p className="min-w-52 flex-1 text-xs text-muted-foreground">
          {t('sourceHint', { source: online ? 'online' : 'offline' })}
        </p>
      </div>
    </form>
  );
}

// What the files of the user's own can be compared with. A record that is not what it
// claims to be, or not final, proves nothing about when, and offline it is the gateway
// that says when.
function evidenceOf(answer: VerifyAnswer): Evidence | null {
  const { contents, verdict, reason } = answer;
  if (contents.length === 0) return null;
  // Of a record that is only checked in part, what is missing is a copy of the content.
  const isSound = verdict === 'valid' || reason === 'content-unavailable';
  return {
    contents: contents
      .filter(({ kind }) => kind === 'file')
      .map(({ hashes }) => hashes.map((one) => ({ alg: one.alg, digestHex: one.digest_hex }))),
    hasLists: contents.some(({ kind }) => kind === 'list'),
    provenAt: isSound && answer.online ? answer.block_time : null,
  };
}

export function RecordCheck({ isHeldOver }: { readonly isHeldOver: boolean }): ReactElement {
  const t = useTranslations('verify');
  const check = useVerifyStore((s) => s.record);
  const cancel = useVerifyStore((s) => s.cancel);
  const checkRecord = useVerifyStore((s) => s.checkRecord);
  const setOnline = useVerifyStore((s) => s.setOnline);
  const answer = check?.status === 'done' ? check.answer : null;
  const found = answer?.record_sha256 ?? null;
  const seen = check?.seen ?? null;
  const isOther = found !== null && seen !== null && found !== seen;
  return (
    <>
      <Form />
      {/* An offline check takes a moment, and downloads nothing. */}
      {check?.status === 'running' && check.online ? (
        <DownloadStatus downloadId={check.downloadId} onCancel={() => cancel('record')} />
      ) : null}
      {check?.status === 'failed' ? (
        <NoOutcome
          testId="verify-run-failed"
          action={
            check.code === 'record-not-stored' ? (
              <Button
                variant="outline"
                size="sm"
                data-testid="verify-run-online"
                onClick={() => {
                  setOnline(true);
                  void checkRecord(check.tx, check.network, true);
                }}
              >
                {t('runOnline')}
              </Button>
            ) : null
          }
        >
          {t(check.code === 'record-not-stored' ? 'runNotStored' : 'runFailed')}
        </NoOutcome>
      ) : null}
      {answer === null ? null : <RecordReport answer={answer} isOther={isOther} />}
      <OwnFiles
        subject="record"
        evidence={answer === null ? null : evidenceOf(answer)}
        isHeldOver={isHeldOver}
      />
      {answer === null ? null : <RecordReportTechnics answer={answer} />}
    </>
  );
}
