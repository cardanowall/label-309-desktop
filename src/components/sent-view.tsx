// Sent: everything the user has published, whichever identity signed it, and above it the
// publications that are not finished.
//
// A row is one of two kinds, which the list does not tell apart: a record published from
// this device, or one that an identity of the user signed elsewhere and that the core has
// found on the chain. What is known about each is in its detail.

import { Send } from 'lucide-react';
import { useCallback, useEffect, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { BarActions, type Action } from './actions';
import { NothingSelected } from './detail';
import { ListDetailFrame } from './list-detail-frame';
import { RowList } from './row-list';
import { SentDetail } from './sent/sent-detail';
import { SentRow } from './sent/sent-row';
import { UnfinishedList } from './sent/unfinished-list';
import { EmptyState } from './ui/empty-state';
import { SearchField } from './ui/search-field';
import { UnfinishedPublication } from './unfinished-publication';
import type { SentDto_Serialize } from '../bindings';
import { useNames } from '../hooks/use-names';
import { useRecordActions } from '../hooks/use-record-actions';
import { useRecordDetail } from '../hooks/use-record-detail';
import { useChangesStore } from '../stores/changes-store';
import { usePublicationsStore } from '../stores/publications-store';
import { useSentStore } from '../stores/sent-store';

const rowIdOf = (row: SentDto_Serialize): string => row.row_id;

export function SentView(): ReactElement {
  const t = useTranslations('sent');
  const tChrome = useTranslations('chrome');
  const { open, rows, hasMore, phase, loadMore, retry, filter, setFilter, ...sent } =
    useSentStore();
  const { selection, select, comparison, compare, stopComparing } = sent;
  const unfinished = usePublicationsStore((s) => s.unfinished);
  const names = useNames();
  const actions = useRecordActions();

  const selectedRowId = selection?.kind === 'record' ? selection.rowId : null;
  const selectedPublicationId = selection?.kind === 'publication' ? selection.id : null;
  // One that ended while it was open is shown as the record it has become.
  const became = usePublicationsStore((s) =>
    selectedPublicationId === null ? undefined : s.ended[selectedPublicationId]?.[0]?.poe_id,
  );

  // The list is read and kept current while the screen is open.
  useEffect(() => open(), [open]);

  const isSearched = filter.search.trim() !== '';
  // The unfinished ones are not searched, so with what was found none of them is shown.
  const selectedPublication =
    (isSearched ? undefined : unfinished.find((one) => one.id === selectedPublicationId)) ?? null;

  // The names of the identities are in the vault, so the core has to be told which of
  // them are meant. What they are called may become known while something is searched for.
  const { identities } = names;
  const searchFor = useCallback(
    (search: string): void => {
      const typed = search.trim().toLocaleLowerCase();
      const meant =
        typed === ''
          ? []
          : identities
              .filter((one) => one.name.toLocaleLowerCase().includes(typed))
              .map((one) => one.id);
      const now = useSentStore.getState().filter;
      if (search === now.search && meant.join() === now.identity_ids.join()) return;
      void setFilter({ search, identity_ids: meant });
    },
    [identities, setFilter],
  );
  useEffect(() => searchFor(useSentStore.getState().filter.search), [searchFor]);

  const selectedRow =
    rows.find((row) =>
      became !== undefined && selectedPublication === null
        ? row.poe_id === became
        : row.row_id === selectedRowId,
    ) ?? null;
  const { status: reading, record } = useRecordDetail(selectedRow?.tx_hash ?? null);
  // What was published from here is known by its bytes, whatever a gateway gives.
  const published = selectedRow?.record_sha256 ?? null;
  const isOther = record !== null && published !== null && record.full.record.sha256 !== published;

  // What the gateway says of the end of a publication, for good or bad, is compared with
  // the chain when it is opened, or when the gateway says it while it is open, without a
  // click. If there was no answer, that happens again the next time it is opened. Nobody
  // waits for the answer about one that is not open any more.
  const shownPoeId = selectedRow?.poe_id ?? null;
  useEffect(() => stopComparing, [shownPoeId, stopComparing]);
  const hasEnded = selectedRow?.status === 'confirmed' || selectedRow?.status === 'failed';
  const uncheckedPoeId =
    hasEnded && selectedRow.tx_hash !== null && selectedRow.chain_verified === null
      ? selectedRow.poe_id
      : null;
  useEffect(() => {
    if (uncheckedPoeId !== null) void compare(uncheckedPoeId);
  }, [uncheckedPoeId, compare]);
  // While its transaction is not final, any new block may be the one that makes it so.
  const newBlocks = useChangesStore((s) => s.records);
  useEffect(() => {
    const last = useSentStore.getState().comparison;
    if (uncheckedPoeId === null || last?.poeId !== uncheckedPoeId) return;
    if (last.state === 'not-confirmed-yet') void compare(uncheckedPoeId, true);
  }, [newBlocks, uncheckedPoeId, compare]);

  const actionsOf = (row: SentDto_Serialize): readonly Action[] => {
    const { tx_hash: txHash, record_sha256: sha256, poe_id: poeId, network } = row;
    if (txHash === null) return [];
    // What was published from here is here, whether a gateway has it or not.
    const bytes = poeId !== null ? { sent: poeId } : { stored: { tx_hash: txHash, sha256 } };
    return [
      actions.verify(txHash, sha256, network),
      actions.supersede(txHash),
      { ...actions.showInExplorer(txHash), startsGroup: true },
      actions.saveBytes(bytes),
    ];
  };
  const [verify, supersede, ...others] = selectedRow === null ? [] : actionsOf(selectedRow);
  const now = new Date();

  return (
    <ListDetailFrame
      listAriaLabel={tChrome('paneList', { name: t('listHeading') })}
      detailAriaLabel={tChrome('paneDetail', { name: t('listHeading') })}
      onClose={(selectedPublication ?? selectedRow) ? () => select(null) : null}
      list={
        <>
          <div className="px-3 py-2">
            <SearchField
              value={filter.search}
              onChange={searchFor}
              label={t('search')}
              testId="sent-search"
            />
          </div>
          {isSearched ? null : (
            <UnfinishedList
              publications={unfinished}
              selectedId={selectedPublicationId}
              onSelect={(id) => select({ kind: 'publication', id })}
            />
          )}
          <RowList
            rows={rows}
            idOf={rowIdOf}
            renderRow={(row, props, selected) => (
              <SentRow
                key={row.row_id}
                row={row}
                props={props}
                selected={selected}
                from={
                  identities.length > 1 ? (names.identity(row.identity_id)?.name ?? null) : null
                }
                actions={actionsOf(row)}
                now={now}
              />
            )}
            selectedId={selectedRow?.row_id ?? null}
            onSelect={(rowId) => select({ kind: 'record', rowId })}
            onClose={() => select(null)}
            label={t('listHeading')}
            empty={
              isSearched ? (
                <EmptyState title={tChrome('nothingFound')} body={t('nothingFoundBody')} />
              ) : (
                <EmptyState
                  icon={<Send size={28} aria-hidden="true" className="text-muted-foreground" />}
                  title={t('emptyTitle')}
                  body={t('empty')}
                />
              )
            }
            phase={phase}
            hasMore={hasMore}
            onMore={loadMore}
            onRetry={retry}
            testId="sent-list"
          />
        </>
      }
      detailTools={
        verify !== undefined && supersede !== undefined ? (
          <BarActions actions={[verify, supersede]} others={others} />
        ) : null
      }
      detail={
        selectedPublication !== null ? (
          <div className="min-h-0 flex-1 scroll-area p-6">
            <UnfinishedPublication key={selectedPublication.id} publication={selectedPublication} />
          </div>
        ) : selectedRow !== null ? (
          <SentDetail
            key={selectedRow.row_id}
            row={selectedRow}
            from={names.identity(selectedRow.identity_id)}
            record={isOther ? null : record}
            recordProblem={isOther ? 'other' : reading === 'failed' ? 'failed' : null}
            comparison={comparison?.poeId === shownPoeId ? (comparison?.state ?? null) : null}
            onCompare={() => {
              if (shownPoeId !== null) void compare(shownPoeId);
            }}
          />
        ) : rows.length > 0 ? (
          <NothingSelected testId="sent-detail-empty">{t('detailEmpty')}</NothingSelected>
        ) : null
      }
    />
  );
}
