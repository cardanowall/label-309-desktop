// @vitest-environment jsdom

// The end of a list, from the keyboard and for a screen reader: where the focus is after
// more rows came, and what is said of them.

import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { useMemo, useState, type ReactElement } from 'react';
import { afterEach, expect, it } from 'vitest';

import { ListEnd } from './list-end';
import { useListboxNavigation } from '../hooks/use-listbox-navigation';
import { DROPPED, FAILED, READ_AGAIN, type ReadingOutcome } from '../lib/paged-list';
import { renderWithIntl } from '../test-support/intl';

// The rows after a reading, and what came of it.
interface Answer {
  readonly ids: readonly string[];
  readonly hasMore: boolean;
  readonly outcome: ReadingOutcome;
}

let bring: (answer: Answer) => Promise<void>;

const more = (...ids: string[]): ReadingOutcome => ({ kind: 'more', ids });

function List(): ReactElement {
  const [ids, setIds] = useState<readonly string[]>(['a', 'b']);
  const [hasMore, setHasMore] = useState(true);
  const [phase, setPhase] = useState<'ready' | 'failed'>('ready');
  const [selected, setSelected] = useState<string | null>(null);
  const [answer, setAnswer] = useState<((outcome: ReadingOutcome) => void) | null>(null);
  const itemIds = useMemo(() => [...ids], [ids]);
  const focus = (id: string | null): void =>
    (id === null ? screen.getByRole('listbox') : screen.getByTestId(id)).focus();
  const listbox = useListboxNavigation({
    itemIds,
    selectedId: selected,
    onSelect: setSelected,
    opensOnTheWay: true,
    focus,
  });
  bring = async (came) => {
    setPhase(came.outcome.kind === 'failed' ? 'failed' : 'ready');
    setIds(came.ids);
    setHasMore(came.hasMore);
    answer?.(came.outcome);
  };
  const asked = (): Promise<ReadingOutcome> => new Promise((resolve) => setAnswer(() => resolve));
  return (
    <>
      <ul {...listbox.containerProps}>
        {ids.map((id) => (
          <li key={id} data-testid={id} {...listbox.optionProps(id)}>
            {id}
          </li>
        ))}
      </ul>
      <ListEnd
        ids={ids}
        hasMore={hasMore}
        phase={phase}
        onMore={asked}
        onRetry={asked}
        focus={focus}
        testId="end"
      />
      <button type="button" data-testid="elsewhere" />
    </>
  );
}

afterEach(cleanup);

// Ask for the next page from the keyboard.
function askForMore(): void {
  const more = screen.getByTestId('end-more');
  more.focus();
  fireEvent.click(more);
}

const said = (): string => screen.getByTestId('end-added').textContent ?? '';

it('goes on from the first new row, and says how many came', async () => {
  renderWithIntl(<List />);
  expect(said()).toBe('');
  askForMore();
  await act(() => bring({ ids: ['a', 'b', 'c', 'd'], hasMore: true, outcome: more('c', 'd') }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('c')));
  expect(said()).toContain('2');

  // The arrows go on from there, though that row is not the selected one.
  fireEvent.keyDown(screen.getByTestId('c'), { key: 'ArrowDown' });
  expect(screen.getByTestId('d').getAttribute('aria-selected')).toBe('true');
});

it('counts only what came below, not what came above meanwhile', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['new', 'a', 'b', 'c'], hasMore: false, outcome: more('c') }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('c')));
  expect(said()).toContain('1');
});

it('goes on from the first new row even when a known one came after it', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['b', 'c', 'a', 'd'], hasMore: false, outcome: more('c', 'd') }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('c')));
  expect(said()).toContain('2');
});

it('says nothing of new rows when the ones that are shown were read again', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['a', 'b'], hasMore: true, outcome: FAILED }));
  const retry = screen.getByTestId('end-retry');
  retry.focus();
  fireEvent.click(retry);
  await act(() => bring({ ids: ['a', 'b'], hasMore: true, outcome: READ_AGAIN }));
  // The button is gone, and the focus is not lost with it.
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('listbox')));
  expect(said()).toBe('');
});

it('leaves a list alone that shows something else by now', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['x', 'y'], hasMore: true, outcome: DROPPED }));
  expect(document.activeElement).toBe(screen.getByTestId('end-more'));
  expect(said()).toBe('');
});

it('goes on from the first new row after the page was tried again', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['a', 'b'], hasMore: true, outcome: FAILED }));
  const retry = screen.getByTestId('end-retry');
  retry.focus();
  fireEvent.click(retry);
  await act(() => bring({ ids: ['a', 'b', 'c'], hasMore: true, outcome: more('c') }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId('c')));
  expect(said()).toContain('1');
});

it('leaves the focus on the list when nothing came and the button is gone', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['a', 'b'], hasMore: false, outcome: more() }));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole('listbox')));
  expect(screen.queryByTestId('end-more')).toBeNull();
});

it('does not take the focus from where the user has gone meanwhile', async () => {
  renderWithIntl(<List />);
  askForMore();
  screen.getByTestId('elsewhere').focus();
  await act(() => bring({ ids: ['a', 'b', 'c'], hasMore: true, outcome: more('c') }));
  await waitFor(() => expect(said()).toContain('1'));
  expect(document.activeElement).toBe(screen.getByTestId('elsewhere'));
});

it('says that the page could not be read, and leaves the way to it', async () => {
  renderWithIntl(<List />);
  askForMore();
  await act(() => bring({ ids: ['a', 'b'], hasMore: true, outcome: FAILED }));
  expect(screen.getByTestId('end-failed').getAttribute('role')).toBe('alert');
  expect(said()).toBe('');
  expect(document.activeElement).toBe(screen.getByTestId('end-more'));
});
