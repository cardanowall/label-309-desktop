// A detail pane whose record is not there yet, or could not be read.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

export function DetailPending({
  failed,
  testId,
}: {
  readonly failed: boolean;
  // The prefix of the test ids.
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('chrome');
  return failed ? (
    <p role="alert" data-testid={`${testId}-error`} className="p-6 text-sm text-destructive-text">
      {t('recordFailed')}
    </p>
  ) : (
    <div aria-busy="true" data-testid={`${testId}-loading`} />
  );
}
