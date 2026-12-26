// The versions of a record: the one it replaces, and those that say they replace it.
//
// Anybody can publish a record that says it replaces another, so it is shown as what the
// record says. The core tells which keys have signed both, which it has checked itself.
// Which of several counts it cannot tell: each signer of a record may name another one. How
// deep a record is says nothing about who wrote it, so the two are told apart.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { SupersedeGraphDto_Serialize, SupersedeNodeDto_Serialize } from '../bindings';
import { useRecordActions } from '../hooks/use-record-actions';
import { DetailSection } from './detail';
import { DepthState, RowState } from './row-state';
import { SignerName } from './signer-name';
import { TxValue } from './tx-ref';
import { Button } from './ui/button';

function Version({
  node,
  label,
  testId,
}: {
  readonly node: SupersedeNodeDto_Serialize;
  // What it is to the record that is shown.
  readonly label: string;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('supersede');
  const { showInExplorer } = useRecordActions();
  const { tx_hash: txHash, present: isStored, shared_signers: signers } = node;
  const hasSharedSigner = signers.length > 0;
  const show = showInExplorer(txHash);
  const ShowIcon = show.icon;
  return (
    <li
      data-testid={testId}
      data-present={isStored ? 'true' : 'false'}
      className="flex flex-col gap-0.5 py-2 first:pt-0 last:pb-0"
    >
      <span className="text-xs text-muted-foreground">{label}</span>
      <div className="flex items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-1">
          <TxValue txHash={txHash} testId={`${testId}-tx`} />
          {isStored ? (
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={show.run}
              aria-label={show.label}
              title={show.label}
              data-testid={`${testId}-show`}
            >
              <ShowIcon aria-hidden="true" />
            </Button>
          ) : null}
        </div>
        <RowState
          tone={hasSharedSigner ? 'good' : 'unknown'}
          state={hasSharedSigner ? 'same-signer' : 'unknown-author'}
        >
          {t(hasSharedSigner ? 'sameSigner' : 'unknownAuthor')}
        </RowState>
      </div>
      {signers.map((key) => (
        <SignerName key={key} signerKey={key} testId={`${testId}-signer`} />
      ))}
      {isStored ? (
        <DepthState confirmations={node.num_confirmations} />
      ) : (
        <span className="text-xs text-muted-foreground" data-testid={`${testId}-not-stored`}>
          {t('notStored')}
        </span>
      )}
    </li>
  );
}

export function SupersedeGraph({
  graph,
}: {
  readonly graph: SupersedeGraphDto_Serialize;
}): ReactElement | null {
  const t = useTranslations('supersede');
  // The core gives the successors in order, those with a shared signer first, then the
  // newer, and no more than fit.
  const { predecessor, successors, more_successors: hasMore } = graph;
  if (predecessor === null && successors.length === 0) return null;
  return (
    <DetailSection heading={t('heading')} testId="supersede-graph">
      <ul className="flex flex-col divide-y divide-border/60">
        {predecessor === null ? null : (
          <Version node={predecessor} label={t('replaces')} testId="supersede-predecessor" />
        )}
        {successors.map((node) => (
          <Version
            key={node.tx_hash}
            node={node}
            label={t('replacedBy')}
            testId={`supersede-successor-${node.tx_hash}`}
          />
        ))}
      </ul>
      {successors.length > 1 ? (
        <p data-testid="supersede-competing" className="text-sm text-warning-text">
          {t('competing')}
        </p>
      ) : null}
      {hasMore ? (
        <p data-testid="supersede-more" className="text-xs text-muted-foreground">
          {t('moreSuccessors')}
        </p>
      ) : null}
      <p data-testid="supersede-advisory" className="text-xs text-muted-foreground">
        {t('advisory')}
      </p>
    </DetailSection>
  );
}
