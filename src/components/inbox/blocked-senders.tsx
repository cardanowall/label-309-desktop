// The senders whose messages the Inbox does not show, with the way to show them again.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { BlockedSenderDto_Serialize } from '../../bindings';
import { formatRowTime } from '../../lib/row-time';
import { cn } from '../../lib/cn';
import { Fingerprint } from '../fingerprint';
import { KeepsFocus } from '../keeps-focus';
import { Button } from '../ui/button';
import { EmptyState } from '../ui/empty-state';

export function BlockedSenders({
  senders,
  onUnblock,
}: {
  readonly senders: readonly BlockedSenderDto_Serialize[];
  readonly onUnblock: (sender: BlockedSenderDto_Serialize) => void;
}): ReactElement {
  const t = useTranslations('inbox');
  const locale = useLocale();
  const now = new Date();
  return (
    <KeepsFocus>
      {senders.length === 0 ? (
        <EmptyState
          testId="inbox-blocked-empty"
          title={t('blockedNone')}
          body={t('blockedEmpty')}
        />
      ) : (
        <div data-testid="inbox-blocked">
          <p className="px-4 pb-3 pt-1 text-xs text-muted-foreground">{t('blockedExplain')}</p>
          <ul className="border-t border-border/60" aria-label={t('blockedHeading')}>
            {senders.map((sender) => (
              <li
                key={sender.ed25519_pub}
                data-testid={`inbox-blocked-${sender.ed25519_pub}`}
                className="flex min-h-15 items-center gap-2.5 border-b border-border/60 px-4 py-2"
              >
                <Fingerprint value={sender.ed25519_pub} size={28} className="shrink-0" decorative />
                <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span
                    className={cn(
                      'truncate text-sm font-medium text-foreground',
                      sender.contact_label === null && 'font-mono text-xs',
                    )}
                  >
                    {sender.contact_label ?? sender.ed25519_pub}
                  </span>
                  <span
                    className="truncate text-xs text-muted-foreground"
                    data-hidden-count={sender.hidden_count}
                  >
                    {t('blockedSince', {
                      when: formatRowTime(sender.blocked_at, locale, now) ?? '',
                    })}
                    {' · '}
                    {t('blockedHiddenCount', { n: sender.hidden_count })}
                  </span>
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => onUnblock(sender)}
                  data-testid={`inbox-unblock-${sender.ed25519_pub}`}
                >
                  {t('unblockSender')}
                </Button>
              </li>
            ))}
          </ul>
        </div>
      )}
    </KeepsFocus>
  );
}
