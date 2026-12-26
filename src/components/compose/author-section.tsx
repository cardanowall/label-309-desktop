// Who publishes, and whether the record says so. The identity that is chosen here is the
// one that is active everywhere.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { IdentityProjection } from '../../bindings';
import { useIdentityLabels } from '../../hooks/use-identity-labels';
import { useComposeStore } from '../../stores/compose-store';
import { Fingerprint } from '../fingerprint';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '../ui/select';
import { CheckRow } from '../check-row';
import { FormSection } from './form-section';

export function AuthorSection({
  identities,
  identityId,
  onChoose,
}: {
  readonly identities: readonly IdentityProjection[];
  readonly identityId: string | null;
  readonly onChoose: (id: string) => void;
}): ReactElement {
  const t = useTranslations('compose');
  const { nameFor } = useIdentityLabels();
  const sign = useComposeStore((s) => s.sign);
  const setSign = useComposeStore((s) => s.setSign);
  return (
    <FormSection heading={t('identityLabel')}>
      <Select value={identityId ?? ''} onValueChange={onChoose}>
        <SelectTrigger data-testid="compose-identity" aria-label={t('identityLabel')}>
          <SelectValue placeholder={t('identityPlaceholder')} />
        </SelectTrigger>
        <SelectContent>
          {identities.map((identity, index) => (
            <SelectItem key={identity.identity_id} value={identity.identity_id}>
              <span className="flex items-center gap-2">
                <Fingerprint
                  value={identity.fingerprint}
                  size={20}
                  className="shrink-0"
                  decorative
                />
                <span className="truncate">{nameFor(identity.identity_id, index)}</span>
              </span>
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      <CheckRow
        label={t('signLabel')}
        hint={t('signHint')}
        checked={sign}
        onChange={setSign}
        testId="compose-sign"
      />
    </FormSection>
  );
}
