// The frames of the screens. Every pane has a bar at its top, with the name of the screen
// or what can be done with what the pane shows, and the content below it scrolls.

import { ArrowLeft } from 'lucide-react';
import { useEffect, useRef, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import { ScreenTitle } from './screen-title';
import { SplitPanes } from './split-panes';
import { Button } from './ui/button';
import { Toolbar } from './ui/toolbar';
import { useIsNarrow } from '../hooks/use-is-narrow';
import { OnePane } from '../hooks/use-is-one-pane';

const LIST = { usual: 360, min: 280, max: 560 };
const DETAIL_MIN = 360;

// Under this there is no room for both.
export const LIST_DETAIL_MIN = LIST.min + DETAIL_MIN;

// A list and, beside it, the row of it that is open. The user sets how wide the list is,
// once for all the screens of this kind, and the app remembers it. In a narrow window the
// open row takes the place of the list, until the user goes back.
export function ListDetailFrame({
  list,
  listTools,
  detail,
  detailTools,
  onClose,
  listAriaLabel,
  detailAriaLabel,
}: {
  readonly list: ReactNode;
  readonly listTools?: ReactNode;
  readonly detail: ReactNode;
  readonly detailTools?: ReactNode;
  // Closes what is open. Null while nothing is.
  readonly onClose: (() => void) | null;
  readonly listAriaLabel: string;
  readonly detailAriaLabel: string;
}): ReactElement {
  const t = useTranslations('chrome');
  const isNarrow = useIsNarrow(LIST_DETAIL_MIN);
  const isOpen = onClose !== null;

  // The keyboard goes along with what is shown: to the open row, and back to where it was in
  // the list.
  const back = useRef<HTMLButtonElement>(null);
  const listPane = useRef<HTMLElement>(null);
  const lastInList = useRef<HTMLElement>(null);
  const wasOpen = useRef(false);
  useEffect(() => {
    if (wasOpen.current === isOpen) return;
    wasOpen.current = isOpen;
    if (!isNarrow) return;
    const last = lastInList.current;
    (isOpen ? back.current : last?.isConnected ? last : listPane.current)?.focus();
  }, [isOpen, isNarrow]);

  return (
    <SplitPanes
      storageId="list-detail"
      width={LIST}
      restMin={DETAIL_MIN}
      alone={isNarrow ? (isOpen ? 'rest' : 'first') : undefined}
      dividerTestId="list-detail-resize-handle"
      className="flex-1"
      first={
        <section
          ref={listPane}
          tabIndex={-1}
          onFocus={({ target }) => {
            lastInList.current = target;
          }}
          aria-label={listAriaLabel}
          data-pane="list"
          className="flex h-full w-full min-w-0 flex-col bg-background outline-none"
        >
          <Toolbar>
            <ScreenTitle />
            <div className="ml-auto flex shrink-0 items-center gap-1">{listTools}</div>
          </Toolbar>
          <OnePane.Provider value={isNarrow}>{list}</OnePane.Provider>
        </section>
      }
      rest={
        <section
          aria-label={detailAriaLabel}
          data-pane="detail"
          className="flex h-full w-full min-w-0 flex-col bg-background"
        >
          <Toolbar className="gap-1">
            {isNarrow && isOpen ? (
              <Button
                ref={back}
                variant="ghost"
                size="icon-sm"
                onClick={onClose}
                aria-label={t('backToList')}
                title={t('backToList')}
                data-testid="back-to-list"
              >
                <ArrowLeft aria-hidden="true" />
              </Button>
            ) : null}
            {detailTools}
          </Toolbar>
          {detail}
        </section>
      }
    />
  );
}

// A screen that is one page. What is in `footer` stays in sight under it.
export function SinglePaneFrame({
  children,
  tools,
  footer,
  ariaLabel,
}: {
  readonly children: ReactNode;
  readonly tools?: ReactNode;
  readonly footer?: ReactNode;
  readonly ariaLabel: string;
}): ReactElement {
  return (
    <section
      aria-label={ariaLabel}
      data-pane="single"
      className="flex min-h-0 flex-1 flex-col bg-background"
    >
      <Toolbar>
        <ScreenTitle />
        <div className="ml-auto flex shrink-0 items-center gap-1">{tools}</div>
      </Toolbar>
      <div className="flex min-h-0 flex-1 flex-col scroll-area">{children}</div>
      {footer}
    </section>
  );
}
