// What a running download is doing, how far it is, and the button that stops it.
// Shared by every surface that starts one. A dialog that has a Cancel of its own gives
// no `onCancel`, so that there are not two.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { Progress } from './ui/progress';
import { formatBytes } from '../lib/format-bytes';
import { useDownloadStore, type DownloadProgress } from '../stores/download-store';

// How much of the phase is done, in percent, or `null` when that is not known.
function percentOf({ phase, doneBytes, totalBytes }: DownloadProgress): number | null {
  if (phase === 'starting' || phase === 'waiting' || totalBytes === null) return null;
  const total = Number(totalBytes);
  return total > 0 ? (Number(doneBytes) / total) * 100 : null;
}

export function DownloadStatus({
  downloadId,
  onCancel,
}: {
  readonly downloadId: string;
  readonly onCancel?: (() => void) | undefined;
}): ReactElement | null {
  const t = useTranslations('downloads');
  const locale = useLocale();
  const progress = useDownloadStore((s) => s.running[downloadId]);
  if (progress === undefined) return null;

  const { phase, doneBytes, totalBytes } = progress;
  const percent = percentOf(progress);
  // What has arrived of a file whose size nobody told.
  const arrived = totalBytes === null && doneBytes !== '0';
  const phaseText = t('phase', { phase });
  return (
    <div
      className="flex w-full max-w-md flex-col gap-1.5"
      data-testid="download-status"
      data-phase={phase}
    >
      <div className="flex items-baseline justify-between gap-3 text-sm">
        {/* The bytes change several times a second, so only the phase is announced. */}
        <span role="status" className="text-foreground">
          {phaseText}
        </span>
        {percent !== null || arrived ? (
          <span className="shrink-0 tabular-nums text-xs text-muted-foreground">
            {totalBytes === null
              ? formatBytes(doneBytes, locale)
              : t('amount', {
                  done: formatBytes(doneBytes, locale),
                  total: formatBytes(totalBytes, locale),
                })}
          </span>
        ) : null}
      </div>
      <Progress value={percent} aria-label={phaseText} />
      {onCancel !== undefined ? (
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={onCancel}
          data-testid="download-cancel"
          className="self-start"
        >
          {t('cancel')}
        </Button>
      ) : null}
    </div>
  );
}
