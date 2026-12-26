// What the pane beside the Inbox shows of a message: who sent it and when, its files, and
// under them who it was sealed to and how it is signed.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { SenderPicture, useSenderOf } from './inbox-row';
import type { InboxItemDto_Serialize } from '../../bindings';
import type { Names } from '../../hooks/use-names';
import type { RecordDetailState } from '../../hooks/use-record-detail';
import { formatBlockTime } from '../../lib/block-time';
import { ContactMark } from '../contact-mark';
import { DetailBody, DetailHeader, Fact, Facts } from '../detail';
import { DetailPending } from '../detail-pending';
import { Fingerprint } from '../fingerprint';
import { RecordFiles, RecordTechnics, SignatureVerdictOf } from '../record-detail';
import { RecordItemAction } from '../record-item-action';
import { DepthState } from '../row-state';

export function InboxDetail({
  item,
  detail,
  names,
}: {
  readonly item: InboxItemDto_Serialize;
  readonly detail: RecordDetailState;
  readonly names: Names;
}): ReactElement {
  const t = useTranslations('inbox');
  const tContacts = useTranslations('contacts');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const sender = useSenderOf()(item);
  // What the gateway has in the transaction by now may be another record than this message,
  // until the list was read again.
  const record = detail.record?.full.record.sha256 === item.sha256 ? detail.record : null;
  // Of several files of a record, some may be sealed to one identity and some to another.
  const to = [...new Set(item.recipients.map((one) => one.identity_id))];

  return (
    <DetailBody testId="inbox-detail">
      <DetailHeader
        picture={<SenderPicture sender={sender} size={40} />}
        title={sender.name}
        mark={sender.isChecked === null ? null : <ContactMark isChecked={sender.isChecked} />}
        isMono={sender.kind === 'stranger'}
        subtitle={
          <span data-testid="inbox-detail-subtitle">
            {formatBlockTime(item.block_time, locale)}
            {sender.kind === 'stranger' ? ` · ${t('trustUnverified')}` : null}
            {sender.isChecked === false ? ` · ${tContacts('markNotChecked')}` : null}
          </span>
        }
        state={<DepthState confirmations={item.num_confirmations} always />}
      />

      {record === null ? (
        <DetailPending
          failed={detail.status === 'failed' || detail.status === 'absent'}
          testId="inbox-detail"
        />
      ) : (
        <RecordFiles
          record={record.full}
          renderAction={(file) => (
            <RecordItemAction
              item={file}
              context="inbox"
              record={record.full.record}
              recipient={item.recipients.find((one) => one.item_idx === file.item_idx)}
            />
          )}
        />
      )}

      <Facts>
        <Fact label={t('sealedForHeading')} testId="inbox-sealed-for">
          <ul className="flex flex-wrap gap-x-4 gap-y-1">
            {to.map((id) => {
              const identity = names.identity(id);
              return identity === null ? null : (
                <li
                  key={id}
                  data-testid={`inbox-recipient-${id}`}
                  className="flex min-w-0 items-center gap-2"
                >
                  <Fingerprint value={identity.key} size={20} className="shrink-0" decorative />
                  <span className="truncate">{identity.name}</span>
                </li>
              );
            })}
          </ul>
        </Fact>
        {record === null ? null : (
          <Fact label={tRecord('signatureLabel')}>
            <SignatureVerdictOf signatures={record.full.signatures} />
          </Fact>
        )}
      </Facts>

      {record === null ? null : <RecordTechnics record={record} />}
    </DetailBody>
  );
}
