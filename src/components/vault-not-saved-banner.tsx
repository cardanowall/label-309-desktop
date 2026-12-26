// Tells that the disk has not confirmed the last change of the vault. The change is in the
// open vault, whatever window made it, so this is told of the vault and not by the form
// that was used, and until the disk has confirmed.

import { type ReactElement, useState } from 'react';
import { useTranslations } from 'use-intl';

import { isOk } from '../lib/ipc';
import { vaultErrorKey, type VaultErrorKey } from '../lib/vault-errors';
import { useLockStore } from '../stores/lock-store';
import { AppBanner } from './app-banner';

export function VaultNotSavedBanner(): ReactElement | null {
  const t = useTranslations('vault');
  const isLasting = useLockStore((s) => s.isLasting);
  const settle = useLockStore((s) => s.settle);
  const [busy, setBusy] = useState(false);
  // Why the last attempt from here came to nothing. One that the disk did not confirm
  // either leaves everything as it was.
  const [failure, setFailure] = useState<VaultErrorKey | null>(null);

  if (isLasting) return null;

  const tryAgain = async (): Promise<void> => {
    setBusy(true);
    const result = await settle();
    setFailure(isOk(result) ? null : vaultErrorKey(result.error.code));
    setBusy(false);
  };

  return (
    <AppBanner
      testId="vault-not-saved-banner"
      state="not-confirmed"
      tone="error"
      title={t('notConfirmedTitle')}
      body={t(failure ?? 'notConfirmedBody')}
      action={{ label: t('confirmAgain'), onClick: () => void tryAgain(), disabled: busy }}
    />
  );
}
