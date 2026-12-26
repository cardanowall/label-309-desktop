// Checking an inclusion certificate: the file somebody was given to prove that a hash was
// in a published list. The core folds the proof, and finds the list on the chain.

import { useCallback, useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { NoOutcome, Outcome, type OutcomeTone } from './outcome';
import { TestNetworkNote } from './test-network-note';
import { OwnFiles, type Evidence } from './own-files';
import type {
  CertificateEntryDto_Serialize,
  CertificateStateDto,
  ChosenFileDto,
} from '../../bindings';
import { formatBlockTime } from '../../lib/block-time';
import { withUnseenShown } from '../../lib/foreign-text';
import { toIcuSelectKey } from '../../lib/icu-select';
import { isKnownHash } from '../../lib/own-file';
import { useDropZone } from '../../lib/use-drop-zone';
import {
  useVerifyStore,
  type CertificateAnswer,
  type CertificateCheck as Check,
} from '../../stores/verify-store';
import { chooseFiles } from '../attached-files';
import { DetailSection, Fact, Facts } from '../detail';
import { DownloadStatus } from '../download-status';
import { DepthState, RowState } from '../row-state';
import { TxValue } from '../tx-ref';
import { Button } from '../ui/button';
import { CopyField } from '../ui/copy-field';
import { Disclosure } from '../ui/disclosure';
import { DropButton } from '../ui/drop-button';
import { Textarea } from '../ui/textarea';

// What was pasted stays: a certificate that is not right may be so for a letter that was
// left out, and one that is not final yet is checked again later.
function Pasted({ startsOpen }: { readonly startsOpen: boolean }): ReactElement {
  const t = useTranslations('certificate');
  const check = useVerifyStore((s) => s.checkCertificate);
  const text = useVerifyStore((s) => s.pasted);
  const setText = useVerifyStore((s) => s.setPasted);
  return (
    <Disclosure label={t('pasteToggle')} startsOpen={startsOpen} testId="certificate-paste-toggle">
      <form
        className="flex flex-col items-start gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (text.trim().length > 0) void check(text);
        }}
      >
        <Textarea
          value={text}
          onChange={(event) => setText(event.target.value)}
          aria-label={t('pasteLabel')}
          spellCheck={false}
          rows={6}
          data-testid="certificate-paste"
          className="font-mono text-xs"
        />
        <Button
          type="submit"
          variant="outline"
          size="sm"
          disabled={text.trim().length === 0}
          data-testid="certificate-paste-submit"
        >
          {t('check')}
        </Button>
      </form>
    </Disclosure>
  );
}

const TONES: Record<CertificateStateDto, OutcomeTone> = {
  confirmed: 'good',
  rejected: 'bad',
  unconfirmed: 'unknown',
};

function Entry({
  entry,
  n,
}: {
  readonly entry: CertificateEntryDto_Serialize;
  readonly n: number;
}): ReactElement {
  const t = useTranslations('certificate');
  const { hash_alg: alg } = entry;
  const hashLabel = alg === null ? t('hash') : isKnownHash(alg) ? alg : t('hashOther');
  return (
    <li
      data-testid={`certificate-entry-${n}`}
      data-proven={entry.is_proven ? 'true' : 'false'}
      className="flex flex-col gap-1 py-2 first:pt-0 last:pb-0"
    >
      <div className="flex items-center justify-between gap-3">
        <span className="text-sm text-foreground">{t('entry', { n: n + 1 })}</span>
        <RowState
          tone={entry.is_proven ? 'good' : 'bad'}
          state={entry.is_proven ? 'in-list' : 'not-proven'}
        >
          {t(entry.is_proven ? 'inList' : 'notProven')}
        </RowState>
      </div>
      {/* The words of whoever made the certificate, and never those of the app. */}
      {entry.label === null ? null : (
        <p className="text-xs break-words text-muted-foreground">
          {t('labelBy')}{' '}
          <bdi className="text-foreground" data-testid={`certificate-entry-${n}-label`}>
            {withUnseenShown(entry.label)}
          </bdi>
        </p>
      )}
      <CopyField label={hashLabel} value={entry.hash_hex} testId={`certificate-entry-${n}-hash`} />
    </li>
  );
}

// As many as are looked through one by one. More of them take the window a while to draw.
const FIRST_ENTRIES = 100;

function Entries({
  entries,
}: {
  readonly entries: readonly CertificateEntryDto_Serialize[];
}): ReactElement {
  const t = useTranslations('certificate');
  const locale = useLocale();
  const [showsAll, setShowsAll] = useState(false);
  const shown = showsAll ? entries : entries.slice(0, FIRST_ENTRIES);
  return (
    <>
      <ul className="flex flex-col divide-y divide-border/60">
        {shown.map((entry, n) => (
          <Entry key={n} entry={entry} n={n} />
        ))}
      </ul>
      {shown.length === entries.length ? null : (
        <Button
          variant="outline"
          size="sm"
          className="self-start"
          onClick={() => setShowsAll(true)}
          data-testid="certificate-entries-all"
        >
          {t('showAll', { count: entries.length.toLocaleString(locale) })}
        </Button>
      )}
    </>
  );
}

function Report({ answer }: { readonly answer: CertificateAnswer }): ReactElement {
  const t = useTranslations('certificate');
  const tVerify = useTranslations('verify');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const { state, reason, entries } = answer;
  return (
    <section className="flex flex-col gap-5" data-testid="certificate-report">
      <Outcome
        tone={reason === 'not-final' ? 'waiting' : TONES[state]}
        title={t('stateTitle', { state })}
        testId="certificate-answer"
        data={{ 'data-state': state, 'data-reason': reason ?? undefined }}
      >
        <p>
          {reason === null
            ? t('confirmedBody', { count: entries.length })
            : t('reason', { reason: toIcuSelectKey(reason) })}
        </p>
      </Outcome>
      <TestNetworkNote network={answer.network} />
      <Facts>
        {answer.block_time === null ? null : (
          <Fact label={tVerify('factPublished')} testId="certificate-published">
            {formatBlockTime(answer.block_time, locale)}
            {answer.confirmations === null ? null : (
              <DepthState confirmations={String(answer.confirmations)} always />
            )}
          </Fact>
        )}
        <Fact label={tRecord('fieldTx')}>
          <TxValue txHash={answer.tx_hash} network={answer.network} testId="certificate-tx" />
        </Fact>
        <Fact label={t('sizeLabel')} testId="certificate-list-size">
          {Number(answer.list_size).toLocaleString(locale)}
        </Fact>
      </Facts>
      {answer.block_time === null ? null : (
        <p
          role="note"
          className="text-sm text-muted-foreground"
          data-testid="certificate-time-note"
        >
          {tVerify('onlineNote')}
        </p>
      )}
      <DetailSection heading={t('entriesHeading')} testId="certificate-entries">
        <Entries entries={entries} />
        {/* It is what the author of the certificate wrote, and proves nothing. */}
        {entries.some(({ label }) => label !== null) ? (
          <p className="text-xs text-muted-foreground">{t('labelNote')}</p>
        ) : null}
      </DetailSection>
    </section>
  );
}

// The files of the user's own, with a place to drop them on that is not that of the
// certificate.
function OwnFilesOf({ answer }: { readonly answer: CertificateAnswer }): ReactElement {
  const addFiles = useVerifyStore((s) => s.addFiles);
  const add = useCallback(
    (files: readonly ChosenFileDto[]) => addFiles('certificate', files),
    [addFiles],
  );
  const { zone, dragging } = useDropZone<HTMLDivElement>(add);
  return (
    <div {...zone}>
      <OwnFiles subject="certificate" evidence={evidenceOf(answer)} isHeldOver={dragging} />
    </div>
  );
}

function evidenceOf({ entries, state, block_time: time }: CertificateAnswer): Evidence {
  return {
    contents: entries.map(({ hash_alg: alg, hash_hex: digestHex }) => [{ alg, digestHex }]),
    hasLists: false,
    provenAt: state === 'confirmed' ? time : null,
  };
}

function failureKey(code: (Check & { status: 'failed' })['code']) {
  if (code === 'invalid-params') return 'notACertificate';
  return code === 'file-unavailable' ? 'fileUnavailable' : 'checkFailed';
}

export function CertificateCheck({ isHeldOver }: { readonly isHeldOver: boolean }): ReactElement {
  const t = useTranslations('certificate');
  const tRecord = useTranslations('recordDetail');
  const check = useVerifyStore((s) => s.certificate);
  const checkCertificate = useVerifyStore((s) => s.checkCertificate);
  const cancel = useVerifyStore((s) => s.cancel);
  const choose = (): void =>
    void chooseFiles(([file]) => {
      if (file !== undefined) void checkCertificate(file);
    });
  const answer = check?.status === 'done' ? check.answer : null;
  const pasted = useVerifyStore((s) => s.pasted);
  const isPasted = check !== null && check.file === null;
  // Where another check may find something else. What is wrong stays wrong.
  const mayChange =
    answer === null
      ? check?.status === 'failed' && check.code !== 'invalid-params'
      : answer.state === 'unconfirmed';
  return (
    <>
      {check === null || isHeldOver ? (
        <DropButton
          isHeldOver={isHeldOver}
          prompt={t('dropPrompt')}
          heldOver={t('dropActive')}
          hint={t('dropHint')}
          onClick={choose}
          testId="certificate-choose"
        />
      ) : (
        <div className="flex items-center justify-between gap-3">
          <span className="min-w-0 truncate text-sm font-medium" data-testid="certificate-name">
            {check.file?.name ?? t('pasted')}
          </span>
          <div className="flex shrink-0 gap-2">
            {mayChange ? (
              <Button
                variant="outline"
                size="sm"
                onClick={() => void checkCertificate(check.file ?? pasted)}
                data-testid="certificate-again"
              >
                {t('again')}
              </Button>
            ) : null}
            <Button variant="outline" size="sm" onClick={choose} data-testid="certificate-choose">
              {t('chooseOther')}
            </Button>
          </div>
        </div>
      )}
      {check?.status === 'running' ? (
        <DownloadStatus downloadId={check.downloadId} onCancel={() => cancel('certificate')} />
      ) : null}
      {check?.status === 'failed' ? (
        <NoOutcome testId="certificate-failed">{t(failureKey(check.code))}</NoOutcome>
      ) : null}
      {answer === null ? null : (
        <>
          <Report answer={answer} />
          {/* One that is wrong proves nothing of any file. */}
          {answer.state === 'rejected' ? null : <OwnFilesOf answer={answer} />}
          <Disclosure label={tRecord('technical')} testId="certificate-technical">
            <CopyField label={t('rootLabel')} value={answer.root_hex} testId="certificate-root" />
          </Disclosure>
        </>
      )}
      {/* Folded again under an answer, and open while there is something to correct. */}
      {check?.status === 'running' ? null : (
        <Pasted key={check?.status} startsOpen={isPasted && answer === null} />
      )}
    </>
  );
}
