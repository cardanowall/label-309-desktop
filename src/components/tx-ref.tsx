// The hash of a transaction, wherever a screen names one.

import { SquareArrowOutUpRight } from 'lucide-react';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { commands, type DeploymentNetwork } from '../bindings';
import { Button } from './ui/button';
import { CopyButton } from './ui/copy-field';
import { useOutcome } from '../hooks/use-outcome';
import { cn } from '../lib/cn';
import { isOk, settled } from '../lib/ipc';

// Its beginning and its end. A short one, or none, stays as it is.
export function truncateTxHash(txHash: string): string {
  return txHash.length > 18 ? `${txHash.slice(0, 10)}…${txHash.slice(-6)}` : txHash;
}

// In a row of a list. The badge tells it from the other hashes a row can have.
export function TxRef({
  txHash,
  className,
}: {
  readonly txHash: string;
  readonly className?: string;
}): ReactElement {
  return (
    <span
      data-testid={`tx-ref-${txHash}`}
      className={cn('inline-flex min-w-0 items-center gap-1.5', className)}
    >
      <span
        aria-hidden="true"
        className="shrink-0 rounded bg-muted px-1 py-px text-[9px] font-semibold uppercase tracking-wide text-muted-foreground"
      >
        TX
      </span>
      <span className="truncate font-mono text-xs text-muted-foreground">
        {truncateTxHash(txHash)}
      </span>
    </span>
  );
}

// The button that shows a transaction on the website of a public explorer. The core makes
// the address.
export function OpenInBrowser({
  txHash,
  network,
  testId,
}: {
  readonly txHash: string;
  // Without it, that of the active gateway, whose records the lists show.
  readonly network?: DeploymentNetwork | undefined;
  // The rendered button is `${testId}-open`.
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  const say = useOutcome();
  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      onClick={() => void say(settled(commands.openInExplorer(txHash, network ?? null)).then(isOk))}
      aria-label={t('openInBrowser')}
      title={t('openInBrowser')}
      data-testid={`${testId}-open`}
      className="shrink-0"
    >
      <SquareArrowOutUpRight aria-hidden="true" />
    </Button>
  );
}

// As a fact about what is shown, with what can be done with it.
export function TxValue({
  txHash,
  network,
  testId,
}: {
  readonly txHash: string;
  readonly network?: DeploymentNetwork;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  return (
    // The buttons are higher than the line of text they stand on.
    <span className="-my-1 flex min-w-0 items-center gap-1">
      <span data-testid={testId} title={txHash} className="truncate font-mono text-xs">
        {truncateTxHash(txHash)}
      </span>
      <CopyButton value={txHash} label={t('copyTx')} testId={testId} />
      <OpenInBrowser txHash={txHash} network={network} testId={testId} />
    </span>
  );
}
