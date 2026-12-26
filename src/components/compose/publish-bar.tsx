// The bar under the form, always in sight: what publishing costs, what is still missing,
// and the button that asks to confirm. While the record is being published it shows how far
// that is.

import { useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { cn } from '../../lib/cn';
import { formatUsdBreakdownMicros, formatUsdMicros, isBelow } from '../../lib/money';
import { isPutInOrderInSettings, publicationProblem } from '../../lib/publication-problems';
import { useComposeStore, type BlockReason as Reason } from '../../stores/compose-store';
import { selectBalance, useProviderStore } from '../../stores/provider';
import { useRouteStore } from '../../stores/route-store';
import { Button } from '../ui/button';
import { PublicationProgress } from '../unfinished-publication';
import { BlockReason } from './block-reason';
import { ConfirmDialog } from './confirm-dialog';
import { shownPrices } from './price-table';

function Price({ isAwaited }: { readonly isAwaited: boolean }): ReactElement | null {
  const t = useTranslations('compose');
  const locale = useLocale();
  const status = useComposeStore((s) => s.quoteStatus);
  const offer = useComposeStore((s) => s.offer);
  const balance = useProviderStore(selectBalance);
  if (status === 'ready' && offer !== null) {
    const isShort = balance !== null && isBelow(balance, offer.price_usd_micros);
    return (
      <p className="flex flex-wrap items-baseline gap-x-2">
        <span
          className="text-base font-semibold text-foreground tabular-nums"
          data-testid="compose-quote-total"
        >
          {formatUsdBreakdownMicros(shownPrices(offer).total, locale)}
        </span>
        {balance === null ? null : (
          <span
            className={cn(
              'text-xs tabular-nums',
              isShort ? 'text-destructive-text' : 'text-muted-foreground',
            )}
            data-testid="compose-balance"
            data-insufficient={isShort}
          >
            {t('priceBalance', { balance: formatUsdMicros(balance, locale) })}
          </span>
        )}
      </p>
    );
  }
  if (!isAwaited) return null;
  return (
    <p role="status" className="text-sm text-muted-foreground" data-testid="compose-quote-awaited">
      {status === 'unavailable' ? t('quoteUnavailable') : t('quoteLoading')}
    </p>
  );
}

// Why the last one did not go through. Nothing was paid for it, or it would stand in the
// place of the form.
function LastProblem(): ReactElement | null {
  const t = useTranslations('compose');
  const tPublication = useTranslations('publication');
  const error = useComposeStore((s) => s.publishError);
  const navigate = useRouteStore((s) => s.navigate);
  const openSettings = useRouteStore((s) => s.openSettings);
  if (error === null) return null;
  if (error === 'cancelled') {
    return (
      <p role="status" className="text-sm text-foreground" data-testid="compose-cancelled">
        {t('publishCancelled')}
      </p>
    );
  }
  const place =
    error === 'already-under-way'
      ? ({ route: 'sent', label: 'viewInSent' } as const)
      : isPutInOrderInSettings(error)
        ? ({ route: 'settings', label: 'ctaOpenSettings' } as const)
        : null;
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
      <p
        role="alert"
        className="text-sm text-destructive-text"
        data-testid="compose-publish-error"
        data-error-code={error}
      >
        {tPublication('problem', { reason: publicationProblem(error) })}
      </p>
      {place === null ? null : (
        <Button
          variant="outline"
          size="sm"
          onClick={() =>
            place.route === 'settings' ? openSettings('gateways') : navigate(place.route)
          }
          data-testid={`compose-problem-${place.route}`}
        >
          {t(place.label)}
        </Button>
      )}
    </div>
  );
}

export function PublishBar({
  reason,
  author,
  onAskAgain,
  onPublish,
}: {
  // The first thing that is missing, or null when there is nothing in the way.
  readonly reason: Reason | null;
  // What the identity is called that publishes.
  readonly author: string;
  readonly onAskAgain: () => void;
  // The user agreed to the offer of this id.
  readonly onPublish: (offerId: string) => void;
}): ReactElement {
  const t = useTranslations('compose');
  const status = useComposeStore((s) => s.quoteStatus);
  const offer = useComposeStore((s) => s.offer);
  const publicationId = useComposeStore((s) => s.publicationId);
  const isPublishing = useComposeStore((s) => s.publishInFlight);
  // A draft that is saved after it was published would be one of what is published.
  const isSaving = useComposeStore((s) => s.draftSaveInFlight);
  const canPublish = reason === null && offer !== null && !isPublishing && !isSaving;

  // When this offer is not good any more, or there is a newer one, the question goes away:
  // they would agree to what they were not shown.
  const [askedAbout, setAskedAbout] = useState<string | null>(null);
  const asked = canPublish && offer.id === askedAbout ? offer : null;

  return (
    <footer
      className="shrink-0 border-t border-border bg-card px-6 py-3"
      data-testid="compose-publish-bar"
      data-quote-status={status}
    >
      <div className="mx-auto flex max-w-2xl flex-col gap-3">
        {isPublishing ? (
          publicationId === null ? null : (
            <PublicationProgress id={publicationId} />
          )
        ) : (
          <>
            <LastProblem />
            <div className="flex items-center justify-between gap-6">
              <div className="flex min-w-0 flex-col gap-1">
                <Price isAwaited={reason?.code === 'needs-quote'} />
                <BlockReason reason={reason} onAskAgain={onAskAgain} />
              </div>
              <Button
                variant="default"
                size="md"
                className="shrink-0"
                onClick={() => setAskedAbout(offer?.id ?? null)}
                disabled={!canPublish}
                data-testid="compose-publish"
              >
                {t('publish')}
              </Button>
            </div>
          </>
        )}
      </div>
      <ConfirmDialog
        offer={asked}
        author={author}
        onClose={() => setAskedAbout(null)}
        onConfirm={() => {
          if (asked === null) return;
          setAskedAbout(null);
          onPublish(asked.id);
        }}
      />
    </footer>
  );
}
