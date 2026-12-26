// The encryption scheme to prefer. It decides for recipients who have an address of each,
// and for the copy the author keeps.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { type Kem } from '../../lib/recipients';
import { useComposeStore } from '../../stores/compose-store';
import { SegmentedControl, SegmentedControlItem } from '../ui/segmented-control';

export function SchemeSelector(): ReactElement {
  const t = useTranslations('compose');
  const schemePreference = useComposeStore((s) => s.schemePreference);
  const setSchemePreference = useComposeStore((s) => s.setSchemePreference);
  return (
    <div className="flex flex-col gap-1.5">
      <span className="text-sm text-foreground">{t('schemeLegend')}</span>
      <SegmentedControl
        value={schemePreference}
        onValueChange={(kem) => setSchemePreference(kem as Kem)}
        aria-label={t('schemeLegend')}
        data-testid="compose-scheme-selector"
        className="max-w-80"
      >
        <SegmentedControlItem value="mlkem768x25519" data-testid="compose-scheme-pqc">
          {t('schemePqcLabel')}
        </SegmentedControlItem>
        <SegmentedControlItem value="x25519" data-testid="compose-scheme-classical">
          {t('schemeClassicalLabel')}
        </SegmentedControlItem>
      </SegmentedControl>
      <p className="text-xs text-muted-foreground">
        {schemePreference === 'x25519' ? t('schemeClassicalHint') : t('schemePqcHint')}
      </p>
    </div>
  );
}
