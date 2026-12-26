// The per-scheme chip a recipient row (and a published-record row) renders.
// The visible label is the human scheme name; the algorithm identity rides
// `title` + `aria-label` only. Tests assert `data-scheme`, never the copy.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { cn } from '../../lib/cn';
import { type Kem } from '../../lib/recipients';

export function SchemeChip({ kem }: { readonly kem: Kem }): ReactElement {
  const t = useTranslations('compose');
  const label = kem === 'mlkem768x25519' ? t('recipientTypePqc') : t('recipientTypeClassical');
  const detail =
    kem === 'mlkem768x25519' ? t('schemeChipPqcDetail') : t('schemeChipClassicalDetail');
  return (
    <span
      data-scheme={kem}
      title={detail}
      aria-label={detail}
      className={cn(
        'inline-flex items-center rounded-full px-2 py-0.5 text-xs font-medium',
        kem === 'mlkem768x25519' ? 'bg-primary/10 text-primary' : 'bg-muted text-muted-foreground',
      )}
    >
      {label}
    </span>
  );
}
