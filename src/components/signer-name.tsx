// Who a signing key is of: what the user calls them, or the beginning of the key.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { ContactMark } from './contact-mark';
import { Fingerprint } from './fingerprint';
import { CopyButton } from './ui/copy-field';
import { useNames } from '../hooks/use-names';
import { cn } from '../lib/cn';

export function SignerName({
  signerKey: key,
  testId,
}: {
  // In hex. One whose signature this device has checked.
  readonly signerKey: string;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('verify');
  const tContacts = useTranslations('contacts');
  const known = useNames().signer(key);
  const isChecked = known?.isChecked ?? null;
  return (
    <span className="flex min-w-0 items-center gap-2" data-testid={testId}>
      <Fingerprint value={key} size={20} className="shrink-0" decorative />
      <span className={cn('truncate', known === null && 'font-mono text-xs')} title={key}>
        {known?.name ?? `${key.slice(0, 16)}…`}
      </span>
      {isChecked === null ? null : <ContactMark isChecked={isChecked} />}
      {isChecked === false ? (
        <span className="shrink-0 text-muted-foreground">{tContacts('markNotChecked')}</span>
      ) : null}
      <CopyButton value={key} label={t('copySigner')} testId={testId} />
    </span>
  );
}
