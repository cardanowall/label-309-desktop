// What is under the last row of a paged list: the way to the next page, or what kept
// the list from being read.

import { useEffect, useRef, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import type { ListState, ReadingOutcome } from '../lib/paged-list';

// That a list could not be read, and the way to try again. What is shown of it, if
// anything, is from before.
export function ReadingFailed({
  onRetry,
  testId,
}: {
  readonly onRetry: () => void;
  // The prefix of the test ids.
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  return (
    <div className="flex flex-col items-start gap-2 px-3 py-4">
      <p role="alert" data-testid={`${testId}-failed`} className="text-xs text-destructive-text">
        {t('listFailed')}
      </p>
      <Button variant="outline" size="sm" onClick={onRetry} data-testid={`${testId}-retry`}>
        {t('retry')}
      </Button>
    </div>
  );
}

export function ListEnd({
  ids,
  hasMore,
  phase,
  onMore,
  onRetry,
  focus,
  testId,
}: {
  // The rows that are shown.
  readonly ids: readonly string[];
  readonly hasMore: boolean;
  readonly phase: ListState<unknown>['phase'];
  // Read the next page, or try the reading again that failed.
  readonly onMore?: () => Promise<ReadingOutcome>;
  readonly onRetry: () => Promise<ReadingOutcome>;
  // Move the focus to a row, or to the list itself.
  readonly focus: (id: string | null) => void;
  // The prefix of the test ids.
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  // What came of the last reading, until the rows it brought are on the screen.
  const [outcome, setOutcome] = useState<ReadingOutcome | null>(null);
  const [added, setAdded] = useState<number | null>(null);
  const buttons = useRef<HTMLDivElement>(null);

  const ask = (read: () => Promise<ReadingOutcome>): void => {
    setAdded(null);
    void read().then(setOutcome);
  };

  useEffect(() => {
    if (outcome === null) return;
    setOutcome(null);
    if (outcome.kind === 'dropped' || outcome.kind === 'failed') return;
    const brought = outcome.kind === 'more' ? outcome.ids : [];
    if (outcome.kind === 'more' && (brought.length > 0 || !hasMore)) setAdded(brought.length);
    // The new rows are above the button, or in place of it. A keyboard goes on from the
    // first of them, unless the user has moved on meanwhile.
    const active = document.activeElement;
    if (active === document.body || (brought.length > 0 && buttons.current?.contains(active))) {
      focus(brought.find((id) => ids.includes(id)) ?? null);
    }
  }, [outcome, hasMore, ids, focus]);

  return (
    <div ref={buttons}>
      {phase === 'failed' ? <ReadingFailed onRetry={() => ask(onRetry)} testId={testId} /> : null}
      {hasMore && onMore !== undefined ? (
        <div className="p-3">
          <Button
            variant="outline"
            size="sm"
            onClick={() => ask(onMore)}
            data-testid={`${testId}-more`}
            className="w-full"
          >
            {t('loadMore')}
          </Button>
        </div>
      ) : null}
      <p role="status" className="sr-only" data-testid={`${testId}-added`}>
        {added !== null ? t('rowsAdded', { n: added }) : null}
      </p>
    </div>
  );
}
