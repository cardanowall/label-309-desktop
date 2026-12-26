// The Explorer: all the records of the gateway's feed, whoever published them, and the
// search among them by the hash of a transaction, by that of a content, or by a file.
//
// Nothing here needs the vault.

import { FileSearch, ListFilter, Search } from 'lucide-react';
import { useCallback, useEffect, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { BarActions, type Action } from './actions';
import { chooseFiles } from './attached-files';
import { DetailPending } from './detail-pending';
import { ExplorerDetail } from './explorer/explorer-detail';
import { countOf, ExplorerFilterLine, ExplorerFilters } from './explorer/explorer-filters';
import { ExplorerRow } from './explorer/explorer-row';
import { FilterLine } from './filter-line';
import { NothingSelected } from './detail';
import { ListDetailFrame } from './list-detail-frame';
import { RowList } from './row-list';
import { Button } from './ui/button';
import { EmptyState } from './ui/empty-state';
import { SearchField } from './ui/search-field';
import type { ChosenFileDto, RecordSummaryDto_Serialize } from '../bindings';
import { useNames } from '../hooks/use-names';
import { useRecordActions } from '../hooks/use-record-actions';
import { useRecordDetail } from '../hooks/use-record-detail';
import { cn } from '../lib/cn';
import { recordKeyOf } from '../lib/record-key';
import { useDropZone } from '../lib/use-drop-zone';
import { MAX_RESULTS, useExplorerStore } from '../stores/explorer-store';

const rowIdOf = (summary: RecordSummaryDto_Serialize): string => summary.tx_hash;

// The file that was searched for, and its digests, so the user sees what was looked for.
function SearchedFileLine(): ReactElement | null {
  const t = useTranslations('explorer');
  const file = useExplorerStore((s) => s.file);
  const setSearch = useExplorerStore((s) => s.setSearch);
  if (file === null) return null;
  return (
    <div className="border-b border-border pb-2">
      <FilterLine
        text={t('fileSearched', { name: file.name })}
        resetLabel={t('fileForget')}
        onReset={() => void setSearch('')}
        testId="explorer-file"
      />
      <div
        data-testid="explorer-file-digests"
        className="flex flex-col gap-0.5 px-4 font-mono text-xs text-muted-foreground"
      >
        <span className="truncate" title={file.sha2_256}>
          {t('searchedSha2', { digest: file.sha2_256 })}
        </span>
        <span className="truncate" title={file.blake2b_256}>
          {t('searchedBlake2b', { digest: file.blake2b_256 })}
        </span>
      </div>
    </div>
  );
}

export function ExplorerView(): ReactElement {
  const t = useTranslations('explorer');
  const tChrome = useTranslations('chrome');
  const { open, mode, filter, search, results, atCap, hasMore, status, ...explorer } =
    useExplorerStore();
  const { notFoundHash, selectedTx, setSearch, searchFile, loadMore, retry, selectRecord } =
    explorer;
  const names = useNames();
  const actions = useRecordActions();
  const detail = useRecordDetail(selectedTx);
  const [isFiltering, setIsFiltering] = useState(false);

  // The list is read and kept current while the screen is open.
  useEffect(() => open(), [open]);

  // One file is searched for, the first.
  const searchFirst = useCallback(
    ([first]: readonly ChosenFileDto[]): void => {
      if (first !== undefined) void searchFile(first);
    },
    [searchFile],
  );
  const { zone, dragging } = useDropZone<HTMLDivElement>(searchFirst);
  const chooseFile = (): Promise<void> => chooseFiles(searchFirst);

  const actionsOf = (record: RecordSummaryDto_Serialize): readonly Action[] => [
    actions.verify(record.tx_hash, record.sha256, record.network),
    actions.supersede(record.tx_hash),
    { ...actions.saveBytes({ stored: recordKeyOf(record) }), startsGroup: true },
  ];
  const [verify, supersede, ...others] =
    detail.status === 'ready' ? actionsOf(detail.record.summary) : [];
  const now = new Date();

  // A record that the gateway does not have may still be found on the chain.
  const missing = (txHash: string, testId: string): ReactElement => (
    <EmptyState
      testId={testId}
      icon={<Search size={28} aria-hidden="true" className="text-muted-foreground" />}
      title={t('notFoundTitle')}
      body={t('notFoundBody')}
      action={
        <Button
          variant="outline"
          size="sm"
          onClick={actions.verify(txHash, null).run}
          data-testid={`${testId}-verify`}
        >
          {t('verifyOnline')}
        </Button>
      }
    />
  );

  return (
    <ListDetailFrame
      listAriaLabel={tChrome('paneList', { name: t('title') })}
      detailAriaLabel={tChrome('paneDetail', { name: t('title') })}
      onClose={selectedTx === null ? null : () => selectRecord(null)}
      listTools={
        <>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={() => void chooseFile()}
            aria-label={t('chooseFile')}
            title={t('chooseFile')}
            data-testid="explorer-choose-file"
          >
            <FileSearch aria-hidden="true" />
          </Button>
          <Button
            variant="ghost"
            size="icon-sm"
            onClick={() => setIsFiltering((is) => !is)}
            disabled={mode !== 'browse'}
            aria-expanded={isFiltering && mode === 'browse'}
            aria-label={t('filtersLabel')}
            title={t('filtersLabel')}
            data-testid="explorer-filter"
          >
            <ListFilter aria-hidden="true" />
          </Button>
        </>
      }
      list={
        <div
          {...zone}
          data-testid="explorer-file-drop"
          className="relative flex min-h-0 flex-1 flex-col"
        >
          <div className="px-3 py-2">
            <SearchField
              value={search}
              onChange={(typed) => void setSearch(typed)}
              label={t('search')}
              testId="explorer-search"
            />
          </div>
          <SearchedFileLine />
          {mode !== 'browse' ? null : isFiltering ? (
            <ExplorerFilters onDone={() => setIsFiltering(false)} />
          ) : (
            <ExplorerFilterLine />
          )}
          {atCap ? (
            <p
              role="status"
              data-testid="explorer-cap-hint"
              className="px-4 pb-2 text-xs text-muted-foreground"
            >
              {t('atCapHint', { n: MAX_RESULTS })}
            </p>
          ) : null}
          {status === 'unclear' ? (
            <EmptyState testId="explorer-unclear" title={t('unclearTitle')} body={t('hint')} />
          ) : status === 'notFound' && notFoundHash !== null ? (
            missing(notFoundHash, 'explorer-not-found')
          ) : (
            <RowList
              rows={results}
              idOf={rowIdOf}
              renderRow={(summary, props, selected) => (
                <ExplorerRow
                  key={summary.tx_hash}
                  summary={summary}
                  props={props}
                  selected={selected}
                  names={names}
                  actions={actionsOf(summary)}
                  now={now}
                />
              )}
              selectedId={selectedTx}
              onSelect={selectRecord}
              onClose={() => selectRecord(null)}
              label={t('title')}
              empty={
                mode === 'browse' ? (
                  countOf(filter) > 0 ? (
                    <EmptyState title={tChrome('nothingFound')} />
                  ) : (
                    <EmptyState
                      icon={
                        <Search size={28} aria-hidden="true" className="text-muted-foreground" />
                      }
                      title={t('emptyTitle')}
                      body={t('emptyBody')}
                    />
                  )
                ) : (
                  <EmptyState title={tChrome('nothingFound')} body={t('nothingFoundBody')} />
                )
              }
              phase={status === 'failed' || status === 'loading' ? status : 'ready'}
              hasMore={hasMore}
              onMore={loadMore}
              onRetry={retry}
              testId="explorer-list"
            />
          )}
          {/* Where a file that is held over the list goes. */}
          {dragging ? (
            <div
              aria-hidden="true"
              className={cn(
                'pointer-events-none absolute inset-2 z-10 flex flex-col items-center justify-center gap-2',
                'rounded-lg border-2 border-dashed border-primary bg-background/90 text-center',
              )}
            >
              <FileSearch size={28} className="text-primary" />
              <p className="text-sm font-medium text-foreground">{t('dropActive')}</p>
              <p className="max-w-60 text-balance text-xs text-muted-foreground">{t('dropHint')}</p>
            </div>
          ) : null}
        </div>
      }
      detailTools={
        verify !== undefined && supersede !== undefined ? (
          <BarActions actions={[verify, supersede]} others={others} />
        ) : null
      }
      detail={
        detail.status === 'ready' ? (
          <ExplorerDetail
            key={detail.record.summary.tx_hash}
            record={detail.record}
            names={names}
          />
        ) : detail.status === 'loading' || detail.status === 'failed' ? (
          <DetailPending failed={detail.status === 'failed'} testId="explorer-detail" />
        ) : selectedTx !== null && detail.status === 'absent' ? (
          missing(selectedTx, 'explorer-detail-not-found')
        ) : results.length > 0 ? (
          <NothingSelected testId="explorer-detail-empty">{t('detailEmpty')}</NothingSelected>
        ) : null
      }
    />
  );
}
