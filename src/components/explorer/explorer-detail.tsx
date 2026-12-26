// What the pane beside the Explorer shows of a record: what anyone can see of it. Files
// that are sealed to someone are opened from the Inbox, where their keys are known.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { SignerPicture, useSignerOf } from './explorer-row';
import type { RecordDetailDto_Serialize } from '../../bindings';
import type { Names } from '../../hooks/use-names';
import { formatBlockTime } from '../../lib/block-time';
import { ContactMark } from '../contact-mark';
import { DetailBody, DetailHeader, Fact, Facts } from '../detail';
import { RecordFiles, RecordTechnics, SignatureVerdictOf } from '../record-detail';
import { RecordItemAction } from '../record-item-action';
import { DepthState } from '../row-state';

export function ExplorerDetail({
  record,
  names,
}: {
  readonly record: RecordDetailDto_Serialize;
  readonly names: Names;
}): ReactElement {
  const t = useTranslations('explorer');
  const tContacts = useTranslations('contacts');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const { summary, full } = record;
  const signer = useSignerOf(names)(summary);
  const isForSomeone = full.items.some(
    ({ envelope }) => envelope !== null && !envelope.has_passphrase && !envelope.opaque,
  );
  return (
    <DetailBody testId="explorer-detail">
      <DetailHeader
        picture={<SignerPicture summary={summary} size={40} />}
        title={signer.name}
        mark={signer.isChecked === null ? null : <ContactMark isChecked={signer.isChecked} />}
        isMono={signer.key !== null && !signer.isKnown}
        subtitle={
          <span>
            {formatBlockTime(summary.block_time, locale)}
            {signer.isChecked === false ? ` · ${tContacts('markNotChecked')}` : null}
          </span>
        }
        state={<DepthState confirmations={summary.num_confirmations} always />}
      />
      <RecordFiles
        record={full}
        renderAction={(item) => (
          <RecordItemAction item={item} context="explorer" record={full.record} />
        )}
      />
      {isForSomeone ? (
        <p role="note" data-testid="explorer-sealed-note" className="text-sm text-muted-foreground">
          {t('sealedNote')}
        </p>
      ) : null}
      <Facts>
        <Fact label={tRecord('signatureLabel')}>
          <SignatureVerdictOf signatures={full.signatures} />
        </Fact>
      </Facts>
      <RecordTechnics record={record} />
    </DetailBody>
  );
}
