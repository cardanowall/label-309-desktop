// What of a backup is new here, or came in, in words.

import { useCallback } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { ArchivedDataDto, ArchiveTakenDto, GatewayNameDto } from '../../bindings';

// The list of them in one sentence, or null if there is nothing.
type Added = (what: {
  readonly identities?: ArchiveTakenDto['identities'];
  readonly keys?: ArchiveTakenDto['keys'];
  readonly data: ArchivedDataDto;
}) => string | null;

export function useAdded(): Added {
  const t = useTranslations('backup');
  const locale = useLocale();
  return useCallback<Added>(
    ({ identities = 0, keys = 0, data }) => {
      const gateways = data.gateways.filter((gateway) => gateway.is_new).length;
      const counts = [
        ['itemIdentities', identities],
        ['itemContacts', data.contacts],
        ['itemReplaced', data.contacts_replaced],
        ['itemSent', data.sent],
        ['itemSentUpdated', data.sent_updated],
        ['itemPublications', data.publications],
        ['itemPublicationsUpdated', data.publications_updated],
        ['itemPublicationsEnded', data.publications_ended],
        ['itemDrafts', data.drafts + data.drafts_in_both],
        ['itemGateways', gateways],
        ['itemKeys', keys],
        ['itemMarks', data.marks],
        ['itemBlocked', data.blocked_senders],
      ] as const;
      const items = counts.flatMap(([item, n]) => (n > 0 ? [t(item, { n })] : []));
      return items.length === 0 ? null : new Intl.ListFormat(locale).format(items);
    },
    [t, locale],
  );
}

// Two gateways can have the same name, so each is said with its address.
export function gatewayNames(gateways: readonly GatewayNameDto[], locale: string): string {
  const names = gateways.map(({ label, base_url }) => `${label} (${base_url})`);
  return new Intl.ListFormat(locale).format(names);
}
