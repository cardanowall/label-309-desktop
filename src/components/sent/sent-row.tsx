// A row of Sent: who the record is for, what is in it, and how far it is.

import { FileLock2, Files, FileText, KeyRound, type LucideIcon } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { SentDto_Serialize } from '../../bindings';
import { formatRowTime } from '../../lib/row-time';
import { ContextActions, type Action } from '../actions';
import { ListRow } from '../list-row';
import { RecordIcon } from '../record-detail';
import type { RowProps } from '../row-list';
import { RowState } from '../row-state';

// How many names fit in a title.
const NAMED = 2;

// Who a record is for, or what it is when it is for everyone.
export function useSentTitle(): (row: SentDto_Serialize) => string {
  const t = useTranslations('sent');
  const tRecord = useTranslations('recordDetail');
  return (row) => {
    switch (row.audience) {
      case 'everyone':
        return row.item_count === 0 ? tRecord('batch') : t('publicRecord');
      case 'author':
        return t('forAuthor');
      case 'passphrase':
        return t('withPassphrase');
      case 'unknown':
        return t('sealedRecord');
      case 'recipients': {
        if (row.contacts.length === 0) return t('recipientCount', { n: row.recipient_count });
        const names = row.contacts.slice(0, NAMED);
        return t('forContacts', {
          names: names.join(', '),
          more: Math.max(0, row.recipient_count - names.length),
        });
      }
    }
  };
}

export function sentIcon(row: SentDto_Serialize): LucideIcon {
  if (row.audience === 'everyone') return row.item_count === 0 ? Files : FileText;
  return row.audience === 'passphrase' ? KeyRound : FileLock2;
}

// How far a record is. What the gateway calls it is one thing. That this device has found
// it on the chain itself, byte by byte, is another. Only that is shown as good, and it holds
// whatever the gateway says.
export function SentState({ row }: { readonly row: SentDto_Serialize }): ReactElement {
  const t = useTranslations('sent');
  if (row.chain_verified !== null) {
    return row.chain_verified ? (
      <RowState tone="good" state="verified">
        {t('stateVerified')}
      </RowState>
    ) : (
      <RowState tone="bad" state="mismatch">
        {t('stateMismatch')}
      </RowState>
    );
  }
  if (row.status === 'failed') {
    return (
      <RowState tone="bad" state="failed">
        {t('statusFailed')}
      </RowState>
    );
  }
  if (row.status === 'confirmed') {
    return (
      <RowState tone="done" state="confirmed">
        {t('statusConfirmed')}
      </RowState>
    );
  }
  return row.status === 'confirming' ? (
    <RowState tone="waiting" state="confirming">
      {t('statusConfirming')}
    </RowState>
  ) : (
    <RowState tone="waiting" state="submitting">
      {t('statusSubmitting')}
    </RowState>
  );
}

export function SentRow({
  row,
  props,
  selected,
  from,
  actions,
  now,
}: {
  readonly row: SentDto_Serialize;
  readonly props: RowProps;
  readonly selected: boolean;
  // The name of the identity that published it, where there are several.
  readonly from: string | null;
  readonly actions: readonly Action[];
  readonly now: Date;
}): ReactElement {
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const titleOf = useSentTitle();
  const what = row.item_count === 0 ? null : tRecord('fileCount', { n: row.item_count });
  return (
    <ListRow
      row={props}
      testId={`sent-row-${row.row_id}`}
      selected={selected}
      picture={<RecordIcon icon={sentIcon(row)} />}
      title={titleOf(row)}
      time={formatRowTime(row.sent_at, locale, now)}
      detail={[what, from].filter((part) => part !== null).join(' · ')}
      state={<SentState row={row} />}
      menu={actions.length > 0 ? <ContextActions actions={actions} /> : undefined}
      data={{ 'data-status': row.status, 'data-source': row.source }}
    />
  );
}
