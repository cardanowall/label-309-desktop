// The shared per-item action resolver for a record's file items, used by the
// Inbox, the Explorer, and Sent so the "how do I open THIS item?" decision lives
// in ONE place and can never drift between the three surfaces.
//
// The item shape (`ItemDetailDto`) tells us the open path:
//   • passphrase-sealed (`envelope.has_passphrase`) → open with the passphrase
//     (all surfaces — possession of the passphrase is the access control).
//   • public with stored content (`envelope == null && uris.length > 0`) → fetch,
//     verify against the on-chain hash, preview + save (all surfaces).
//   • recipient-sealed (`envelope != null && !has_passphrase`) → the recipient
//     decrypt path on the Inbox / Sent (when a held identity matched the item),
//     nothing per-item on the Explorer (the public verifier; its record-level
//     "open in Inbox" note stands).
//   • sealed under identifiers this version does not know (`envelope.opaque`) → nothing.
//   • hash-only public (`envelope == null && uris.length == 0`) → nothing: there is
//     nothing to fetch, and the record shows the hashes themselves.
//
// The recipient decrypt path needs a matched slot, which only the Inbox holds
// (from its trial-decrypt scan). The Explorer and Sent have no per-item match
// data, so they pass no recipient — a recipient-sealed item then surfaces the
// same not-addressed state the Inbox shows for an item held by no identity.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { FileOpenControl } from './file-open-control';
import { PassphraseOpenControl } from './passphrase-open-control';
import { commands } from '../bindings';
import type {
  InboxKeyDto,
  InboxRecipientDto,
  ItemDetailDto_Serialize,
  RecordKey,
} from '../bindings';
import { recordKeyOf } from '../lib/record-key';
import { selectSensitiveDisabled, useLockStore } from '../stores/lock-store';
import { itemAddress, sealedItemAddress } from '../stores/opened-store';

// The surface asking for an item's action. Only the recipient-sealed branch
// differs by context, but naming it keeps the resolver's intent explicit.
export type ItemActionContext = 'inbox' | 'explorer' | 'sent';

// The note a recipient-sealed item shows in Sent, where the sender holds no
// per-item trial-decrypt match: a copy sealed to the sender is matched by the
// inbox scan and opens from the Inbox; a copy sealed only to other recipients
// cannot be opened by the sender at all. Either way, the Inbox is where an
// openable copy appears, so guide the user there rather than showing no action.
function SealedOpenFromInboxNote({ itemIdx }: { readonly itemIdx: number }): ReactElement {
  const t = useTranslations('recordDetail');
  return (
    <p
      role="note"
      data-testid={`record-item-sealed-from-inbox-${itemIdx}`}
      className="text-xs text-muted-foreground"
    >
      {t('sealedOpenFromInbox')}
    </p>
  );
}

export function RecordItemAction({
  item,
  context,
  record,
  recipient,
}: {
  readonly item: ItemDetailDto_Serialize;
  readonly context: ItemActionContext;
  readonly record: RecordKey;
  // The matched recipient slot for this item (Inbox only). Absent on the Explorer
  // and Sent, which hold no per-item trial-decrypt match.
  readonly recipient?: InboxRecipientDto | undefined;
}): ReactElement | null {
  // Only what is sealed to an identity needs its key, and so an open vault.
  const isLocked = useLockStore(selectSensitiveDisabled);
  // Sealed in a way this version does not know: there is no way to open it here.
  if (item.envelope?.opaque === true) return null;
  // 1. Passphrase-sealed → open with the passphrase (all surfaces).
  if (item.envelope?.has_passphrase === true) {
    return (
      <PassphraseOpenControl
        // Another file gets a control of its own: an open dialog and what was typed in it
        // belong to the file they were meant for.
        key={itemAddress(record, item.item_idx)}
        record={record}
        itemIdx={item.item_idx}
      />
    );
  }
  // 2. Public with stored content → fetch, verify, preview, save (all surfaces).
  if (item.envelope === null && item.uris.length > 0) {
    return (
      <FileOpenControl
        address={itemAddress(record, item.item_idx)}
        command={(downloadId, locks) =>
          commands.openPublicItem(downloadId, recordKeyOf(record), item.item_idx, locks)
        }
      />
    );
  }
  // 3. Recipient-sealed (envelope present, no passphrase stanza).
  if (item.envelope !== null) {
    // The Explorer is the public verifier — no decrypt here; its record-level
    // "open in Inbox" note carries the guidance.
    if (context === 'explorer') {
      return null;
    }
    // The Inbox holds the matched slot → the recipient decrypt control.
    if (recipient !== undefined) {
      const key: InboxKeyDto = {
        record: recordKeyOf(record),
        item_idx: item.item_idx,
        slot_idx: Number(recipient.slot_idx),
        identity_id: recipient.identity_id,
      };
      return (
        <FileOpenControl
          address={sealedItemAddress(key)}
          command={(downloadId, locks) => commands.openInboxItem(downloadId, key, locks)}
          disabled={isLocked}
        />
      );
    }
    // No matched recipient: on Sent, direct the user to the Inbox where an
    // openable copy appears. On the Inbox itself, a non-matched item of a matched
    // record is addressed to others — render nothing.
    return context === 'sent' ? <SealedOpenFromInboxNote itemIdx={item.item_idx} /> : null;
  }
  return null;
}
