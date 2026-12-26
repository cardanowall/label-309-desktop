// Two panes side by side with a divider between them. The first is as wide as the user
// made it, in pixels: a wider window gives the room to the second one, and the width is
// the same after a restart. Where there is no room for both, one of them is shown alone.

import { useState, type ReactElement, type ReactNode } from 'react';
import { Group, Panel, Separator, usePanelRef } from 'react-resizable-panels';
import { useTranslations } from 'use-intl';

import { cn } from '../lib/cn';

export interface SplitPanesProps {
  // What the width is kept under, one for each kind of split.
  readonly storageId: string;
  // In pixels.
  readonly width: { readonly usual: number; readonly min: number; readonly max: number };
  readonly restMin: number;
  readonly dividerTestId: string;
  // The one that is shown, when there is no room for both.
  readonly alone?: 'first' | 'rest' | undefined;
  readonly className?: string;
  readonly first: ReactNode;
  readonly rest: ReactNode;
}

function kept(key: string): number | null {
  const width = Number(localStorage.getItem(key) ?? Number.NaN);
  return Number.isFinite(width) && width > 0 ? width : null;
}

export function SplitPanes({
  storageId,
  width,
  restMin,
  dividerTestId,
  alone,
  className,
  first,
  rest,
}: SplitPanesProps): ReactElement {
  const t = useTranslations('chrome');
  const key = `cw-pane-width:${storageId}`;
  const pane = usePanelRef();
  const [initial] = useState(() =>
    Math.min(width.max, Math.max(width.min, kept(key) ?? width.usual)),
  );
  return (
    <Group
      id={storageId}
      orientation="horizontal"
      // Both stay in the page, with what is typed in them and how far they are scrolled.
      className={cn(
        'flex min-h-0 min-w-0',
        alone === 'first' && '[&>:first-child]:grow! [&>:not(:first-child)]:hidden!',
        alone === 'rest' && '[&>:last-child]:grow! [&>:not(:last-child)]:hidden!',
        className,
      )}
      onLayoutChanged={(_, { isUserInteraction }) => {
        // What the window makes of the width while it is narrow is not what the user chose.
        const size = pane.current?.getSize().inPixels;
        if (isUserInteraction && size) localStorage.setItem(key, String(Math.round(size)));
      }}
    >
      <Panel
        id={`${storageId}-first`}
        panelRef={pane}
        defaultSize={`${initial}px`}
        minSize={`${width.min}px`}
        maxSize={`${width.max}px`}
        groupResizeBehavior="preserve-pixel-size"
        className="flex"
      >
        {first}
      </Panel>
      {/* Wider to the pointer than it is on the screen, over the panes beside it. */}
      <Separator
        id={dividerTestId}
        aria-label={t('paneDivider')}
        className="group/handle relative z-10 -mx-1 flex w-2 cursor-col-resize items-stretch justify-center bg-transparent outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-0"
      >
        <span
          aria-hidden="true"
          className="pointer-events-none w-px self-stretch bg-border transition-colors group-hover/handle:bg-ring group-focus-visible/handle:bg-ring group-data-[separator=active]/handle:bg-ring"
        />
      </Separator>
      <Panel id={`${storageId}-rest`} minSize={`${restMin}px`} className="flex">
        {rest}
      </Panel>
    </Group>
  );
}
