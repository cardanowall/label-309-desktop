// What is shown when a publication is finished, in the place of the form: the same must
// not be published a second time with one more click. A record is called published once the
// gateway says that it is on the blockchain. One it did not get there is among them too. Each record shows its
// transaction, once it is known, and the scheme it was sealed under when that tells the records
// apart. From here it goes to Sent, or to a new record.

import { CheckCircle2, XCircle } from 'lucide-react';
import { useEffect, useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { useComposeStore, type PublishedRecord } from '../../stores/compose-store';
import { useRouteStore } from '../../stores/route-store';
import { SinglePaneFrame } from '../list-detail-frame';
import { RowState } from '../row-state';
import { TxRef } from '../tx-ref';
import { Button } from '../ui/button';
import { CopyButton } from '../ui/copy-field';
import { SchemeChip } from './scheme-chip';

// The same words as in Sent.
function PublishedState({ status }: { readonly status: string }): ReactElement {
  const t = useTranslations('sent');
  switch (status) {
    case 'confirmed':
      return (
        <RowState tone="done" state="confirmed">
          {t('statusConfirmed')}
        </RowState>
      );
    case 'failed':
      return (
        <RowState tone="bad" state="failed">
          {t('statusFailed')}
        </RowState>
      );
    case 'confirming':
      return (
        <RowState tone="waiting" state="confirming">
          {t('statusConfirming')}
        </RowState>
      );
    default:
      return (
        <RowState tone="waiting" state="submitting">
          {t('statusSubmitting')}
        </RowState>
      );
  }
}

export function PublishSuccess({
  published,
}: {
  // The records of the publication, as far as the window has heard of them. All of them
  // are in Sent.
  readonly published: readonly PublishedRecord[];
}): ReactElement {
  const t = useTranslations('compose');
  const sentByPoeId = useComposeStore((s) => s.sentByPoeId);
  const reset = useComposeStore((s) => s.reset);
  const navigate = useRouteStore((s) => s.navigate);
  const statusOf = ({ record }: PublishedRecord): string =>
    sentByPoeId[record.poe_id]?.status ?? record.status;
  const failed = published.filter((one) => statusOf(one) === 'failed').length;
  const good = published.length - failed;
  const isOnChain = published.every((one) => ['confirmed', 'failed'].includes(statusOf(one)));

  // The form is gone, and what had the focus in it: go on from here. Who has gone somewhere
  // else in the window meanwhile stays there.
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    if (document.activeElement === document.body) heading.current?.focus();
  }, []);

  return (
    <SinglePaneFrame ariaLabel={t('title')}>
      <div className="mx-auto flex w-full max-w-2xl flex-col gap-6 p-6">
        <div
          className="flex flex-col items-center gap-3 pt-6 text-center"
          data-testid="compose-success"
          data-published={isOnChain ? good : 0}
          data-submitted={good}
        >
          {good > 0 ? (
            <CheckCircle2 size={40} aria-hidden="true" className="text-success-text" />
          ) : (
            <XCircle size={40} aria-hidden="true" className="text-destructive-text" />
          )}
          {/* It changes while it is looked at, once they are on the blockchain. */}
          <div role="status" className="flex flex-col items-center gap-3">
            <h2
              ref={heading}
              tabIndex={-1}
              data-testid="compose-success-heading"
              className="text-lg font-medium text-foreground outline-none"
            >
              {good === 0
                ? t('publishedNone')
                : isOnChain
                  ? t('publishedN', { n: good })
                  : t('submittedN', { n: good })}
            </h2>
            {good > 0 ? (
              <p className="max-w-prose text-sm text-muted-foreground">
                {t(isOnChain ? 'publishedOnChainHint' : 'publishedHint')}
              </p>
            ) : null}
          </div>
          {failed > 0 ? (
            <p
              role="alert"
              className="max-w-prose text-sm text-foreground"
              data-testid="compose-success-failed"
            >
              {t('publishedFailed', { n: failed })}
            </p>
          ) : null}
        </div>
        <ul className="flex flex-col gap-2" data-testid="compose-success-list">
          {published.map((one) => {
            const { record, kem } = one;
            const txHash = sentByPoeId[record.poe_id]?.tx_hash ?? record.tx_hash;
            return (
              <li
                key={record.poe_id}
                data-testid="compose-success-row"
                className="flex items-center justify-between gap-3 rounded-lg border border-border bg-card p-4"
              >
                <div className="flex min-w-0 flex-col gap-1">
                  <span className="flex items-center gap-2 text-xs text-muted-foreground">
                    {t('txLabel')}
                    {kem !== null ? <SchemeChip kem={kem} /> : null}
                  </span>
                  {txHash !== null ? (
                    <span
                      className="flex min-w-0 items-center gap-1"
                      data-testid="compose-success-tx"
                    >
                      <TxRef txHash={txHash} />
                      <CopyButton
                        value={txHash}
                        label={t('copyTxHash')}
                        testId="compose-success-tx"
                      />
                    </span>
                  ) : (
                    <span
                      className="text-sm text-muted-foreground"
                      data-testid="compose-success-tx-pending"
                    >
                      {statusOf(one) === 'failed' ? t('txNone') : t('txPending')}
                    </span>
                  )}
                </div>
                <PublishedState status={statusOf(one)} />
              </li>
            );
          })}
        </ul>
        <div className="flex flex-wrap items-center justify-center gap-2">
          <Button
            variant="default"
            size="md"
            onClick={() => navigate('sent')}
            data-testid="compose-success-view-sent"
          >
            {t('viewInSent')}
          </Button>
          <Button variant="outline" size="md" onClick={reset} data-testid="compose-success-again">
            {t('composeAnother')}
          </Button>
        </div>
      </div>
    </SinglePaneFrame>
  );
}
