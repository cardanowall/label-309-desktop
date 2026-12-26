// The list of a mail client: one row under another, all of one height, of which one is
// open beside it. Inbox, Sent, Explorer and Drafts are such lists.
//
// A list may have tens of thousands of rows, so only those on the screen are in the
// page, and the one that is open or has the focus wherever it is: a row that left the
// page would take the focus with it. The next page is read before the user gets to the
// end of this one; the button there is for whoever comes by keyboard or voice.

import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from 'react';

import { ListEnd } from './list-end';
import { Skeleton } from './ui/skeleton';
import { useIsOnePane } from '../hooks/use-is-one-pane';
import { useListboxNavigation, type ListboxOptionProps } from '../hooks/use-listbox-navigation';
import type { ListState, ReadingOutcome } from '../lib/paged-list';

export const ROW_HEIGHT = 60;

// Rows above and below the visible ones that are there before they are scrolled to.
const AHEAD = 8;
// How near the end the next page is asked for.
const NEAR_END = 25 * ROW_HEIGHT;
// Until the pane has been measured.
const ASSUMED_HEIGHT = 900;

export interface RowProps extends ListboxOptionProps {
  readonly style: { readonly top: number; readonly height: number };
  readonly 'aria-setsize': number;
  readonly 'aria-posinset': number;
  readonly onClick: () => void;
}

export function RowList<Row>({
  rows,
  idOf,
  renderRow,
  selectedId,
  onSelect,
  onDismiss,
  onClose,
  label,
  empty,
  phase = 'ready',
  hasMore = false,
  onMore,
  onRetry,
  testId,
}: {
  readonly rows: readonly Row[];
  readonly idOf: (row: Row) => string;
  // `props` go on the <li> of the row.
  readonly renderRow: (row: Row, props: RowProps, selected: boolean) => ReactElement;
  readonly selectedId: string | null;
  readonly onSelect: (id: string) => void;
  // Delete on a row, for a list one can take rows out of.
  readonly onDismiss?: (id: string) => void;
  readonly onClose?: () => void;
  readonly label: string;
  // Shown in place of the rows when there are none.
  readonly empty: ReactNode;
  readonly phase?: ListState<unknown>['phase'];
  readonly hasMore?: boolean;
  readonly onMore?: () => Promise<ReadingOutcome>;
  readonly onRetry?: () => Promise<ReadingOutcome>;
  readonly testId: string;
}): ReactElement {
  const scroller = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(0);
  const ids = useMemo(() => rows.map(idOf), [rows, idOf]);

  useLayoutEffect(() => {
    const pane = scroller.current!;
    const measure = (): void => setHeight(pane.clientHeight);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(pane);
    return () => observer.disconnect();
  }, []);

  // The row that gets the focus once it is in the page, or the list itself.
  const [wanted, setWanted] = useState<{ readonly id: string | null } | null>(null);
  const [focused, setFocused] = useState<string | null>(null);
  const reveal = useCallback(
    (id: string): void => {
      const index = ids.indexOf(id);
      const pane = scroller.current;
      if (index === -1 || pane === null) return;
      const from = index * ROW_HEIGHT;
      const visible = pane.clientHeight || ASSUMED_HEIGHT;
      if (from < pane.scrollTop) pane.scrollTop = from;
      else if (from + ROW_HEIGHT > pane.scrollTop + visible) {
        pane.scrollTop = from + ROW_HEIGHT - visible;
      }
      setTop(pane.scrollTop);
    },
    [ids],
  );
  const focus = useCallback(
    (id: string | null): void => {
      if (id !== null) reveal(id);
      setWanted({ id });
    },
    [reveal],
  );

  const listbox = useListboxNavigation({
    itemIds: ids,
    selectedId,
    onSelect,
    // The first row the user came by would take the place of the list.
    opensOnTheWay: !useIsOnePane(),
    focus,
    onDismiss,
    onClose,
  });

  useLayoutEffect(() => {
    if (wanted === null) return;
    const element = document.getElementById(
      wanted.id === null ? listbox.containerProps.id : listbox.optionProps(wanted.id).id,
    );
    // A list without rows has nothing else to stand on.
    (element ?? scroller.current)?.focus({ preventScroll: true });
    setWanted(null);
  }, [wanted, listbox]);

  // A row that is taken out of the list passes the focus on to the one that comes in its
  // place, so the keys go on from there.
  const focusedAt = useRef(-1);
  useLayoutEffect(() => {
    if (focused === null) {
      focusedAt.current = -1;
      return;
    }
    const index = ids.indexOf(focused);
    if (index !== -1) {
      focusedAt.current = index;
      return;
    }
    setFocused(null);
    const heir = ids[Math.min(focusedAt.current, ids.length - 1)];
    if (heir === undefined) scroller.current?.focus({ preventScroll: true });
    else focus(heir);
  }, [ids, focused, focus]);

  // What is open is in sight when the list is opened again.
  const opened = useRef(false);
  useEffect(() => {
    if (opened.current || ids.length === 0) return;
    opened.current = true;
    if (selectedId !== null) reveal(selectedId);
  }, [ids, selectedId, reveal]);

  const reading = useRef(false);
  const onScroll = (): void => {
    const pane = scroller.current!;
    setTop(pane.scrollTop);
    const left = pane.scrollHeight - pane.scrollTop - pane.clientHeight;
    if (left > NEAR_END || !hasMore || phase !== 'ready' || !onMore || reading.current) return;
    reading.current = true;
    void onMore().finally(() => {
      reading.current = false;
    });
  };

  const shown = useMemo(() => {
    const first = Math.max(0, Math.floor(top / ROW_HEIGHT) - AHEAD);
    const last = Math.ceil((top + (height || ASSUMED_HEIGHT)) / ROW_HEIGHT) + AHEAD;
    const indexes = new Set<number>();
    for (let index = first; index < Math.min(last, ids.length); index += 1) indexes.add(index);
    for (const id of [selectedId, focused, wanted?.id ?? null]) {
      const index = id === null ? -1 : ids.indexOf(id);
      if (index !== -1) indexes.add(index);
    }
    // In the order of the list, which is the one a screen reader reads them in.
    return [...indexes].sort((a, b) => a - b);
  }, [top, height, ids, selectedId, focused, wanted]);

  return (
    <div
      ref={scroller}
      tabIndex={-1}
      onScroll={onScroll}
      data-testid={`${testId}-scroller`}
      className="flex min-h-0 flex-1 flex-col scroll-area outline-hidden"
    >
      {rows.length === 0 && phase === 'loading' ? (
        <LoadingRows testId={testId} />
      ) : rows.length === 0 && phase === 'ready' ? (
        <div className="flex flex-1 flex-col" data-testid={`${testId}-empty`}>
          {empty}
        </div>
      ) : (
        <ul
          {...listbox.containerProps}
          aria-label={label}
          aria-busy={phase === 'loading'}
          onFocus={(event) => {
            const option = event.target.closest('[role="option"]');
            setFocused(ids.find((id) => listbox.optionProps(id).id === option?.id) ?? null);
          }}
          onBlur={() => setFocused(null)}
          className="relative shrink-0 outline-none"
          style={{ height: rows.length * ROW_HEIGHT }}
        >
          {shown.map((index) => {
            const id = ids[index]!;
            return renderRow(
              rows[index]!,
              {
                ...listbox.optionProps(id),
                style: { top: index * ROW_HEIGHT, height: ROW_HEIGHT },
                'aria-setsize': hasMore ? -1 : ids.length,
                'aria-posinset': index + 1,
                onClick: () => onSelect(id),
              },
              id === selectedId,
            );
          })}
        </ul>
      )}
      {onRetry ? (
        <ListEnd
          ids={ids}
          hasMore={hasMore}
          phase={phase}
          onMore={onMore}
          onRetry={onRetry}
          focus={focus}
          testId={testId}
        />
      ) : null}
    </div>
  );
}

// The shape of the rows that are on their way.
function LoadingRows({ testId }: { readonly testId: string }): ReactElement {
  return (
    <div aria-busy="true" data-testid={`${testId}-loading`}>
      {Array.from({ length: 6 }, (_, index) => (
        <div
          key={index}
          className="flex items-center gap-2.5 border-b border-border/60 px-4"
          style={{ height: ROW_HEIGHT }}
        >
          <Skeleton className="size-7 rounded-md" />
          <div className="flex flex-1 flex-col gap-1.5">
            <Skeleton className="h-3 w-2/5" />
            <Skeleton className="h-2.5 w-3/5" />
          </div>
        </div>
      ))}
    </div>
  );
}
