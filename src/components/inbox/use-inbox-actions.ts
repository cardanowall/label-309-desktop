// What can be done with a message, the same from the bar over it, from the menu of its row
// and by the Delete key.

import { Ban, EyeOff, Mail, MailOpen, Reply, Undo2, UserPlus } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslations } from 'use-intl';

import { useSenderOf } from './inbox-row';
import type {
  BlockedSenderDto_Serialize,
  ContactDto_Serialize,
  InboxItemDto_Serialize,
} from '../../bindings';
import { useOutcome } from '../../hooks/use-outcome';
import { useRecordActions } from '../../hooks/use-record-actions';
import { hasAddress } from '../../lib/recipients';
import { recordKeyOf } from '../../lib/record-key';
import { useComposeStore } from '../../stores/compose-store';
import { useContactsStore } from '../../stores/contacts-store';
import { useInboxStore } from '../../stores/inbox-store';
import { useRouteStore } from '../../stores/route-store';
import type { Action } from '../actions';

// The sender the user is about to write down, and the contact it already is, if there is
// only the address missing.
export interface SenderToAdd {
  readonly key: string;
  readonly existing: ContactDto_Serialize | null;
}

export interface InboxActions {
  // The way to answer, or what is missing for it. Null when there is no one to answer.
  readonly reply: (item: InboxItemDto_Serialize) => Action | null;
  readonly read: (item: InboxItemDto_Serialize) => Action;
  readonly dismiss: (item: InboxItemDto_Serialize) => Action;
  readonly others: (item: InboxItemDto_Serialize) => readonly Action[];
  readonly unblock: (sender: BlockedSenderDto_Serialize) => void;
}

export function useInboxActions(add: (sender: SenderToAdd) => void): InboxActions {
  const t = useTranslations('inbox');
  const contacts = useContactsStore((s) => s.contacts);
  const navigate = useRouteStore((s) => s.navigate);
  const say = useOutcome();
  const senderOf = useSenderOf();
  const record = useRecordActions();

  return useMemo(() => {
    const inbox = useInboxStore.getState();

    const setBlocked = (key: string, name: string, isBlocked: boolean): void =>
      void say(inbox.blockSender(key, isBlocked), {
        text: t(isBlocked ? 'blockedDone' : 'unblockedDone', { name }),
        undo: () => inbox.blockSender(key, !isBlocked),
      });

    const setDismissed = (item: InboxItemDto_Serialize): void => {
      const { dismissed } = item;
      const { markDismissed } = useInboxStore.getState();
      void say(markDismissed(item, !dismissed), {
        text: t(dismissed ? 'restoredDone' : 'dismissedDone'),
        undo: () => markDismissed(item, dismissed),
      });
    };

    return {
      reply: (item) => {
        const { kind, key } = senderOf(item);
        if (key === null || kind === 'self') return null;
        const contact = contacts.find((one) => one.ed25519_pub === key) ?? null;
        if (contact === null) {
          return {
            id: 'add-contact',
            label: t('addToContacts'),
            icon: UserPlus,
            run: () => add({ key, existing: null }),
          };
        }
        if (!hasAddress(contact)) {
          return {
            id: 'add-address',
            label: t('replyNeedsAddress'),
            icon: UserPlus,
            run: () => add({ key, existing: contact }),
          };
        }
        return {
          id: 'reply',
          label: t('reply'),
          icon: Reply,
          run: () => {
            // While something is being published, the composer shows that instead.
            useComposeStore.getState().prefillReply(contact);
            navigate('compose');
          },
        };
      },
      read: (item) => ({
        id: 'read',
        label: item.read ? t('markUnread') : t('markRead'),
        icon: item.read ? Mail : MailOpen,
        run: () => void say(inbox.markRead(item, !item.read)),
      }),
      dismiss: (item) => ({
        id: 'dismiss',
        label: item.dismissed ? t('restore') : t('dismiss'),
        icon: item.dismissed ? Undo2 : EyeOff,
        run: () => setDismissed(item),
      }),
      others: (item) => {
        const { kind, key, name } = senderOf(item);
        return [
          { ...record.verify(item.tx_hash, item.sha256, item.network), startsGroup: true },
          record.showInExplorer(item.tx_hash),
          record.supersede(item.tx_hash),
          record.saveBytes({ stored: recordKeyOf(item) }),
          ...(key === null || kind === 'self'
            ? []
            : [
                {
                  id: 'block',
                  label: t('block'),
                  icon: Ban,
                  isDestructive: true,
                  startsGroup: true,
                  run: () => setBlocked(key, name, true),
                },
              ]),
        ];
      },
      unblock: ({ ed25519_pub: key, contact_label: label }) =>
        setBlocked(key, label ?? `${key.slice(0, 16)}…`, false),
    };
  }, [t, contacts, navigate, say, senderOf, record, add]);
}
