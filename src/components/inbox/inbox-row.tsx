// A row of the Inbox: who sent it, what is in it, and whether it was read.

import { CircleHelp } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { InboxItemDto_Serialize } from '../../bindings';
import { formatRowTime } from '../../lib/row-time';
import { ContextActions, type Action } from '../actions';
import { ContactMark } from '../contact-mark';
import { Fingerprint, type FingerprintSize } from '../fingerprint';
import { ListRow } from '../list-row';
import { RecordIcon } from '../record-detail';
import type { RowProps } from '../row-list';
import { DepthState } from '../row-state';

// How much of a key stands for a sender the user has no name for.
const KEY_CHARS = 16;

export interface Sender {
  // What the row tells the kinds apart by.
  readonly kind: 'self' | 'contact' | 'stranger' | 'nobody';
  readonly name: string;
  // Null for a record that is not signed.
  readonly key: string | null;
  // Whether the user has made sure that a contact has this key. Null for anybody else.
  readonly isChecked: boolean | null;
}

export function useSenderOf(): (item: InboxItemDto_Serialize) => Sender {
  const t = useTranslations('inbox');
  return ({ trust, signer_ed25519: key }) => {
    const isChecked = null;
    if (key === null) return { kind: 'nobody', name: t('unsignedSender'), key, isChecked };
    if (trust.kind === 'self') return { kind: 'self', name: t('trustSelf'), key, isChecked };
    if (trust.kind === 'contact') {
      return { kind: 'contact', name: trust.label, key, isChecked: trust.is_checked };
    }
    return { kind: 'stranger', name: `${key.slice(0, KEY_CHARS)}…`, key, isChecked };
  };
}

export function SenderPicture({
  sender,
  size,
}: {
  readonly sender: Sender;
  readonly size: FingerprintSize;
}): ReactElement {
  return sender.key === null ? (
    <RecordIcon icon={CircleHelp} />
  ) : (
    <Fingerprint value={sender.key} size={size} decorative />
  );
}

export function InboxRow({
  item,
  props,
  selected,
  to,
  actions,
  now,
}: {
  readonly item: InboxItemDto_Serialize;
  readonly props: RowProps;
  readonly selected: boolean;
  // The names of the identities it was sealed to, where there are several to choose from.
  readonly to: string | null;
  readonly actions: readonly Action[];
  readonly now: Date;
}): ReactElement {
  const t = useTranslations('inbox');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const sender = useSenderOf()(item);
  const files = tRecord('fileCount', { n: item.item_count });
  return (
    <ListRow
      row={props}
      testId={`inbox-row-${item.tx_hash}`}
      selected={selected}
      isNew={!item.read}
      newLabel={t('unreadMarker')}
      picture={<SenderPicture sender={sender} size={28} />}
      title={sender.name}
      mark={sender.isChecked === null ? null : <ContactMark isChecked={sender.isChecked} />}
      isMono={sender.kind === 'stranger'}
      isMuted={sender.kind === 'nobody'}
      time={formatRowTime(item.block_time, locale, now)}
      detail={to === null ? files : t('filesFor', { files, names: to })}
      state={<DepthState confirmations={item.num_confirmations} />}
      menu={<ContextActions actions={actions} />}
      data={{ 'data-sender': sender.kind, 'data-read': item.read ? 'true' : 'false' }}
    />
  );
}
