// Who can open the files of the record. It is one choice, so that sealing to people and
// with a passphrase at once, which there is no such record of, cannot be asked for.

import { TriangleAlert } from 'lucide-react';
import { useId, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { useComposeStore } from '../../stores/compose-store';
import { Notice } from '../ui/notice';
import { RadioCard, RadioCards } from '../ui/radio-cards';
import { PassphraseField, type NewPassphrase } from '../vault-fields';
import { CheckRow } from '../check-row';
import { FormSection } from './form-section';
import { MissingAddresses } from './missing-addresses';
import { ReaddressedNotices } from './readdressed';
import { RecipientsPicker } from './recipient-picker';
import { SchemeSelector } from './scheme-selector';

interface PassphraseFieldsProps {
  readonly passphrase: NewPassphrase;
  readonly onPassphraseChange: (typed: NewPassphrase) => void;
}

// The passphrase to seal with, typed twice.
function PassphraseFields({ passphrase, onPassphraseChange }: PassphraseFieldsProps): ReactElement {
  const t = useTranslations('compose');
  const errorId = useId();
  const isMismatch = passphrase.again.length > 0 && passphrase.first !== passphrase.again;
  return (
    <div className="flex flex-col gap-3">
      <PassphraseField
        isNew
        label={t('passphraseLabel')}
        value={passphrase.first}
        onChange={(first) => onPassphraseChange({ ...passphrase, first })}
        testId="compose-passphrase"
      />
      <PassphraseField
        isNew
        label={t('passphraseConfirmLabel')}
        value={passphrase.again}
        onChange={(again) => onPassphraseChange({ ...passphrase, again })}
        errorId={isMismatch ? errorId : undefined}
        testId="compose-passphrase-confirm"
      />
      {isMismatch ? (
        <p
          id={errorId}
          role="alert"
          data-testid="compose-passphrase-mismatch"
          className="text-xs text-destructive-text"
        >
          {t('passphraseMismatch')}
        </p>
      ) : null}
      {/* What is sealed is public, so a weak passphrase can be guessed at leisure. */}
      <p className="text-xs text-muted-foreground">{t('passphraseStrengthWarning')}</p>
    </div>
  );
}

// What publishing files in the clear means, and that the user knows it.
function PublicWarning(): ReactElement {
  const t = useTranslations('compose');
  const publicAck = useComposeStore((s) => s.publicAck);
  const setPublicAck = useComposeStore((s) => s.setPublicAck);
  // Without files there is nothing that would be open to everyone.
  const hasFiles = useComposeStore((s) => s.files.length > 0);
  return (
    <div
      role="note"
      data-testid="compose-public-warning"
      className="flex flex-col gap-2.5 rounded-lg border border-warning bg-warning/10 p-3"
    >
      <p className="flex items-start gap-2 text-sm text-warning-text">
        <TriangleAlert size={16} aria-hidden="true" className="mt-0.5 shrink-0" />
        {t('publicWarningBody')}
      </p>
      {hasFiles ? (
        <CheckRow
          label={t('publicAckLabel')}
          checked={publicAck}
          onChange={setPublicAck}
          testId="compose-public-ack"
        />
      ) : null}
    </div>
  );
}

function ForPeople(): ReactElement {
  const t = useTranslations('compose');
  const sealToSelf = useComposeStore((s) => s.sealToSelf);
  const setSealToSelf = useComposeStore((s) => s.setSealToSelf);
  return (
    <div className="flex flex-col gap-4">
      <RecipientsPicker />
      <ReaddressedNotices />
      <MissingAddresses />
      <CheckRow
        label={t('selfCopyLabel')}
        hint={sealToSelf ? t('selfCopyHint') : t('selfCopyOffWarning')}
        checked={sealToSelf}
        onChange={setSealToSelf}
        testId="compose-self-copy"
      />
      <SchemeSelector />
    </div>
  );
}

export function PrivacySection(props: PassphraseFieldsProps): ReactElement {
  const t = useTranslations('compose');
  const sealMode = useComposeStore((s) => s.sealMode);
  const setSealMode = useComposeStore((s) => s.setSealMode);
  const isOnlyList = useComposeStore((s) => s.merkleEnabled && s.files.length === 0);
  return (
    <FormSection heading={t('privacyLegend')} hint={t('privacyHint')}>
      {isOnlyList ? (
        <Notice testId="compose-list-not-encrypted">{t('listNotEncrypted')}</Notice>
      ) : null}
      <RadioCards name="compose-seal-mode" value={sealMode} onChange={setSealMode}>
        <RadioCard
          value="people"
          title={t('privacyModePeople')}
          hint={t('privacyModePeopleHint')}
          testId="compose-privacy-people"
        >
          <ForPeople />
        </RadioCard>
        <RadioCard
          value="passphrase"
          title={t('privacyModePassphrase')}
          hint={t('privacyModePassphraseHint')}
          testId="compose-privacy-passphrase"
        >
          <PassphraseFields {...props} />
        </RadioCard>
        <RadioCard
          value="public"
          title={t('privacyModePublic')}
          hint={t('privacyModePublicHint')}
          testId="compose-privacy-public"
        >
          <PublicWarning />
        </RadioCard>
        <RadioCard
          value="hashes-only"
          title={t('privacyModeHashesOnly')}
          hint={t('privacyModeHashesOnlyHint')}
          testId="compose-privacy-hashes-only"
        />
      </RadioCards>
    </FormSection>
  );
}
