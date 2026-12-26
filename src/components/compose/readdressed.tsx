// The recipients whose address in the address book has changed since they were chosen. It is
// said where they are chosen, and again before anything is published.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { useComposeStore } from '../../stores/compose-store';
import { Notice } from '../ui/notice';

export function ReaddressedNotices(): ReactElement | null {
  const t = useTranslations('compose');
  const locale = useLocale();
  const readdressed = useComposeStore((s) => s.readdressed);
  const isForPeople = useComposeStore((s) => s.sealMode === 'people');
  if (readdressed.length === 0 || !isForPeople) return null;
  const names = (isGone: boolean): string =>
    new Intl.ListFormat(locale).format(
      readdressed.filter((one) => one.isGone === isGone).map((one) => one.label),
    );
  return (
    <>
      {readdressed.every((one) => one.isGone) ? null : (
        <Notice testId="compose-readdressed">{t('readdressed', { names: names(false) })}</Notice>
      )}
      {readdressed.some((one) => one.isGone) ? (
        <Notice testId="compose-unaddressed">{t('unaddressed', { names: names(true) })}</Notice>
      ) : null}
    </>
  );
}
