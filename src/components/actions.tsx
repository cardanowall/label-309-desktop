// What can be done with a record, a contact or a draft, said once and offered in every
// place the user may look for it: the bar over the detail, the menu behind its three dots,
// and the menu of the right mouse button on the row.

import { Ellipsis, type LucideIcon } from 'lucide-react';
import { Fragment, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { ContextMenuItem, ContextMenuSeparator } from './ui/context-menu';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from './ui/dropdown-menu';

export interface Action {
  readonly id: string;
  readonly label: string;
  readonly icon: LucideIcon;
  readonly run: () => void;
  // It takes something away.
  readonly isDestructive?: boolean;
  // There is a line above it in a menu.
  readonly startsGroup?: boolean;
}

// The items of a context menu.
export function ContextActions({ actions }: { readonly actions: readonly Action[] }): ReactElement {
  return (
    <>
      {actions.map(({ id, label, icon: Icon, run, isDestructive = false, startsGroup }, index) => (
        <Fragment key={id}>
          {startsGroup === true && index > 0 ? <ContextMenuSeparator /> : null}
          <ContextMenuItem onSelect={run} destructive={isDestructive} data-testid={`menu-${id}`}>
            <Icon aria-hidden="true" />
            {label}
          </ContextMenuItem>
        </Fragment>
      ))}
    </>
  );
}

// The same behind three dots.
export function MoreActions({ actions }: { readonly actions: readonly Action[] }): ReactElement {
  const t = useTranslations('chrome');
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('moreActions')}
          title={t('moreActions')}
          data-testid="more-actions"
        >
          <Ellipsis aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        {actions.map(
          ({ id, label, icon: Icon, run, isDestructive = false, startsGroup }, index) => (
            <Fragment key={id}>
              {startsGroup === true && index > 0 ? <DropdownMenuSeparator /> : null}
              <DropdownMenuItem
                onSelect={run}
                destructive={isDestructive}
                data-testid={`action-${id}`}
              >
                <Icon aria-hidden="true" />
                {label}
              </DropdownMenuItem>
            </Fragment>
          ),
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

// What the bar over a detail offers: at its left end what the user most likely wants to do,
// at its right end the rest, and behind the three dots what is needed seldom.
export function BarActions({
  main,
  actions = [],
  others = [],
}: {
  readonly main?: Action | null | undefined;
  readonly actions?: readonly Action[];
  readonly others?: readonly Action[];
}): ReactElement {
  return (
    <>
      {main == null ? null : <ActionButton action={main} isMain />}
      <div className="ml-auto flex shrink-0 items-center gap-1">
        {actions.map((action) => (
          <ActionButton key={action.id} action={action} />
        ))}
        {others.length === 0 ? null : <MoreActions actions={others} />}
      </div>
    </>
  );
}

// One of them as a button of a bar: with its name, or, where there is no room for that,
// as an icon that says it to who points at it and to a screen reader.
export function ActionButton({
  action: { id, label, icon: Icon, run },
  isMain = false,
  isDisabled = false,
}: {
  readonly action: Action;
  readonly isMain?: boolean;
  readonly isDisabled?: boolean;
}): ReactElement {
  if (isMain) {
    return (
      <Button size="sm" onClick={run} disabled={isDisabled} data-testid={`action-${id}`}>
        <Icon aria-hidden="true" />
        <span className="truncate">{label}</span>
      </Button>
    );
  }
  return (
    <Button
      variant="ghost"
      size="icon-sm"
      onClick={run}
      disabled={isDisabled}
      aria-label={label}
      title={label}
      data-testid={`action-${id}`}
    >
      <Icon aria-hidden="true" />
    </Button>
  );
}
