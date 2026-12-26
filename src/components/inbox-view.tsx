// The Inbox: the sealed records that the search in the background has found for the
// identities of the user.
//
// What was found is shown while the vault is locked too; only the files need its keys. A
// message is one record, however many of its files and however many of the identities it
// was sealed to.

import { Inbox as InboxIcon, RefreshCw } from 'lucide-react';
import { useEffect, useMemo, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { BarActions } from './actions';
import { ContactDialog } from './contact-dialog';
import { BlockedSenders } from './inbox/blocked-senders';
import { InboxDetail } from './inbox/inbox-detail';
import { InboxFilterLine, InboxFilterMenu } from './inbox/inbox-filter';
import { InboxRow } from './inbox/inbox-row';
import { useInboxActions, type SenderToAdd } from './inbox/use-inbox-actions';
import { NothingSelected } from './detail';
import { ListDetailFrame } from './list-detail-frame';
import { ListEnd } from './list-end';
import { RowList } from './row-list';
import { Button } from './ui/button';
import { EmptyState } from './ui/empty-state';
import { Progress } from './ui/progress';
import { SearchField } from './ui/search-field';
import type { InboxIdentityScanDto, InboxItemDto_Serialize } from '../bindings';
import { useNames } from '../hooks/use-names';
import { useRecordDetail } from '../hooks/use-record-detail';
import { cn } from '../lib/cn';
import { useInboxStore } from '../stores/inbox-store';
import { useOpenedStore } from '../stores/opened-store';

const rowIdOf = (item: InboxItemDto_Serialize): string => item.tx_hash;

// How much of the records was searched for an identity, in percent. The numbers may be
// larger than a JavaScript number can hold.
function percentSearched({ scanned_seq, target_seq }: InboxIdentityScanDto): number {
  const target = BigInt(target_seq);
  if (target <= 0n) return 100;
  return Math.max(0, Math.min(100, Number((BigInt(scanned_seq) * 100n) / target)));
}

// How far the first search for an identity is, which goes through all the records there
// are. Of several, the one that is the furthest behind counts.
function FirstSearch(): ReactElement | null {
  const t = useTranslations('inbox');
  const behind = useInboxStore((s) => s.scan)?.identities.filter((one) => !one.backfilled) ?? [];
  if (behind.length === 0) return null;
  const percent = Math.min(...behind.map(percentSearched));
  return (
    <div
      role="status"
      data-testid="inbox-backfill"
      data-backfill-percent={percent}
      className="flex flex-col gap-1.5 border-t border-border bg-card px-4 py-2.5 text-xs text-muted-foreground"
    >
      <div className="flex items-center justify-between gap-2">
        <span>{t('backfillTitle')}</span>
        <span className="tabular-nums">{t('backfillProgress', { percent })}</span>
      </div>
      <Progress value={percent} aria-label={t('backfillTitle')} />
    </div>
  );
}

function Refresh(): ReactElement {
  const t = useTranslations('inbox');
  const isScanning = useInboxStore((s) => s.scan?.scanning ?? false);
  const { triggerScan, refresh } = useInboxStore.getState();
  return (
    <Button
      variant="ghost"
      size="icon-sm"
      onClick={() => {
        void triggerScan();
        void refresh();
      }}
      aria-label={t('refresh')}
      title={t('refresh')}
      data-testid="inbox-refresh"
      data-scanning={isScanning ? 'true' : 'false'}
    >
      <RefreshCw aria-hidden="true" className={cn(isScanning && 'motion-safe:animate-spin')} />
    </Button>
  );
}

export function InboxView(): ReactElement {
  const t = useTranslations('inbox');
  const tChrome = useTranslations('chrome');
  const { open, items, hasMore, phase, scope, search, openTx, blockedSenders, ...inbox } =
    useInboxStore();
  const { openMessage, setSearch, loadMore, retry } = inbox;
  const closeFiles = useOpenedStore((s) => s.closeAll);
  const names = useNames();
  const [adding, setAdding] = useState<SenderToAdd | null>(null);
  const actions = useInboxActions(setAdding);

  // The list is read and kept current while the screen is open.
  useEffect(() => open(), [open]);

  const openItem = useMemo(
    () => items.find((item) => rowIdOf(item) === openTx) ?? null,
    [items, openTx],
  );
  const detail = useRecordDetail(openItem?.tx_hash ?? null);

  const hasSeveral = names.identities.length > 1;
  const recipientsOf = (item: InboxItemDto_Serialize): string =>
    [...new Set(item.recipients.map((one) => names.identity(one.identity_id)?.name))]
      .filter((name) => name !== undefined)
      .join(', ');
  const reply = openItem === null ? null : actions.reply(openItem);
  const now = new Date();

  const messages = (
    <RowList
      rows={items}
      idOf={rowIdOf}
      renderRow={(item, props, selected) => {
        const answer = actions.reply(item);
        return (
          <InboxRow
            key={item.tx_hash}
            item={item}
            props={props}
            selected={selected}
            to={hasSeveral ? recipientsOf(item) : null}
            actions={[
              ...(answer === null ? [] : [answer]),
              actions.read(item),
              actions.dismiss(item),
              ...actions.others(item),
            ]}
            now={now}
          />
        );
      }}
      selectedId={openTx}
      onSelect={openMessage}
      onDismiss={(id) => {
        const item = items.find((one) => rowIdOf(one) === id);
        if (item !== undefined) actions.dismiss(item).run();
      }}
      onClose={closeFiles}
      label={t('listHeading')}
      empty={
        search.trim() !== '' ? (
          <EmptyState title={tChrome('nothingFound')} body={t('nothingFoundBody')} />
        ) : scope === 'inbox' ? (
          <EmptyState
            icon={<InboxIcon size={28} aria-hidden="true" className="text-muted-foreground" />}
            title={t('emptyTitle')}
            body={t('emptyBody')}
          />
        ) : (
          <EmptyState title={t(scope === 'unread' ? 'unreadNone' : 'dismissedNone')} />
        )
      }
      phase={phase}
      hasMore={hasMore}
      onMore={loadMore}
      onRetry={retry}
      testId="inbox-list"
    />
  );

  return (
    <>
      <ListDetailFrame
        listAriaLabel={tChrome('paneList', { name: t('listHeading') })}
        detailAriaLabel={tChrome('paneDetail', { name: t('listHeading') })}
        onClose={openItem === null ? null : () => openMessage(null)}
        listTools={
          <>
            <Refresh />
            <InboxFilterMenu identities={names.identities} />
          </>
        }
        list={
          <>
            {scope === 'blocked' ? null : (
              <div className="px-3 py-2">
                <SearchField
                  value={search}
                  onChange={(typed) => void setSearch(typed)}
                  label={t('search')}
                  testId="inbox-search"
                />
              </div>
            )}
            <InboxFilterLine identities={names.identities} />
            {scope !== 'blocked' ? (
              messages
            ) : phase === 'ready' ? (
              <div className="flex min-h-0 flex-1 flex-col scroll-area">
                <BlockedSenders senders={blockedSenders} onUnblock={actions.unblock} />
              </div>
            ) : (
              <div className="flex-1">
                <ListEnd
                  ids={[]}
                  hasMore={false}
                  phase={phase}
                  onMore={retry}
                  onRetry={retry}
                  focus={() => {}}
                  testId="inbox-list"
                />
              </div>
            )}
            <FirstSearch />
          </>
        }
        detailTools={
          openItem === null ? null : (
            <BarActions
              main={reply}
              actions={[actions.read(openItem), actions.dismiss(openItem)]}
              others={actions.others(openItem)}
            />
          )
        }
        detail={
          openItem !== null ? (
            <InboxDetail key={openItem.tx_hash} item={openItem} detail={detail} names={names} />
          ) : items.length > 0 && scope !== 'blocked' ? (
            <NothingSelected testId="inbox-detail-empty">{t('detailEmpty')}</NothingSelected>
          ) : null
        }
      />
      <ContactDialog
        open={adding !== null}
        onOpenChange={(isOpen) => {
          if (!isOpen) setAdding(null);
        }}
        existing={adding?.existing ?? null}
        intro={adding?.existing === null ? t('addSenderIntro') : undefined}
        prefill={adding?.existing === null ? { signingKey: adding.key } : undefined}
        onSaved={() => setAdding(null)}
      />
    </>
  );
}
