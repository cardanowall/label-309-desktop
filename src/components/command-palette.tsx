// The command palette: everything the app can do from anywhere, found by typing a part of
// its name. The focus stays in the field; the arrows move through what is found.

import { type KeyboardEvent, type ReactElement, useEffect, useId, useMemo, useState } from 'react';
import { useTranslations } from 'use-intl';

import { useGatewayDialogs } from './gateway-dialogs';
import { Dialog, DialogPanel, DialogTitle } from './ui/dialog';
import {
  useCommands,
  type Command,
  type CommandDialogs,
  type CommandGroup,
} from '../hooks/use-commands';
import { cn } from '../lib/cn';
import { usePaletteStore } from '../stores/palette-store';

// Of the identities and of the contacts there may be any number.
const MOST_PEOPLE = 8;

const GROUPS: readonly CommandGroup[] = ['screens', 'actions', 'identities', 'contacts'];

// Letters without their case and accents, so that both can be left out when typing.
function plain(text: string): string {
  return text.normalize('NFD').replace(/\p{M}/gu, '').toLocaleLowerCase();
}

// The groups of what has every word of `typed` in its name. The people are not listed
// before something is typed.
function found(commands: readonly Command[], typed: string): readonly (readonly Command[])[] {
  const words = plain(typed).split(/\s+/).filter(Boolean);
  const matches = commands.filter(({ label }) => {
    const name = plain(label);
    return words.every((word) => name.includes(word));
  });
  return GROUPS.map((group) => {
    const ofGroup = matches.filter((command) => command.group === group);
    const isOfPeople = group === 'identities' || group === 'contacts';
    if (!isOfPeople) return ofGroup;
    return words.length === 0 ? [] : ofGroup.slice(0, MOST_PEOPLE);
  }).filter((ofGroup) => ofGroup.length > 0);
}

function Palette({
  onRun,
  ...dialogs
}: CommandDialogs & { readonly onRun: (command: Command) => void }): ReactElement {
  const t = useTranslations('palette');
  const tChrome = useTranslations('chrome');
  const commands = useCommands(dialogs);
  const [typed, setTyped] = useState('');
  const groups = useMemo(() => found(commands, typed), [commands, typed]);
  const rows = groups.flat();
  // The one Enter runs: the first, until the arrows or the pointer go to another.
  const [wanted, setWanted] = useState<string | null>(null);
  const active = rows.find(({ id }) => id === wanted) ?? rows[0] ?? null;
  const listId = useId();
  const elementId = (id: string): string => `${listId}-command-${id}`;
  const headingId = (group: CommandGroup): string => `${listId}-group-${group}`;

  const activeElementId = active === null ? undefined : elementId(active.id);
  useEffect(() => {
    if (activeElementId === undefined) return;
    document.getElementById(activeElementId)?.scrollIntoView({ block: 'nearest' });
  }, [activeElementId]);

  const onKeyDown = (event: KeyboardEvent): void => {
    // While a word is being put together, these keys are for that.
    // In a WebKit webview the key that ends it comes after it, and only its code tells.
    const isComposing = event.nativeEvent.isComposing || event.keyCode === 229;
    if (isComposing || active === null) return;
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step !== undefined) {
      event.preventDefault();
      const next = (rows.indexOf(active) + step + rows.length) % rows.length;
      setWanted(rows[next]!.id);
    } else if (event.key === 'Enter') {
      event.preventDefault();
      onRun(active);
    }
  };

  return (
    <>
      {/* It has the focus all the time, so there is nothing to mark it for. */}
      <input
        role="combobox"
        aria-expanded={rows.length > 0}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={activeElementId}
        aria-label={t('field')}
        placeholder={t('field')}
        autoComplete="off"
        spellCheck={false}
        value={typed}
        onChange={(event) => {
          setTyped(event.target.value);
          setWanted(null);
        }}
        onKeyDown={onKeyDown}
        data-testid="palette-field"
        className="h-12 shrink-0 border-0 border-b border-border! bg-transparent px-4 text-base text-foreground shadow-none! outline-hidden placeholder:text-muted-foreground"
      />
      <div
        id={listId}
        role="listbox"
        aria-label={t('title')}
        // A click in the list leaves the focus in the field.
        onMouseDown={(event) => event.preventDefault()}
        className="min-h-0 flex-1 scroll-area p-1.5"
      >
        {groups.map((ofGroup) => {
          const { group } = ofGroup[0]!;
          return (
            <div key={group} role="group" aria-labelledby={headingId(group)} className="pb-1">
              <div
                id={headingId(group)}
                className="px-2.5 pb-1 pt-2 text-xs font-medium text-muted-foreground"
              >
                {t('group', { group })}
              </div>
              {ofGroup.map((command) => (
                <div
                  key={command.id}
                  id={elementId(command.id)}
                  role="option"
                  aria-selected={command === active}
                  onClick={() => onRun(command)}
                  onPointerMove={() => setWanted(command.id)}
                  data-testid={`palette-${command.id}`}
                  className={cn(
                    'flex h-9 cursor-default items-center gap-2.5 rounded-md px-2.5 text-sm text-foreground',
                    '[&_svg]:size-4 [&_svg]:shrink-0',
                    command === active && 'bg-primary/12',
                  )}
                >
                  {command.icon}
                  <span className="min-w-0 flex-1 truncate">{command.label}</span>
                  {command.shortcut === undefined ? null : (
                    <span className="shrink-0 text-xs text-muted-foreground">
                      {command.shortcut}
                    </span>
                  )}
                </div>
              ))}
            </div>
          );
        })}
        {rows.length > 0 ? null : (
          <p
            role="status"
            data-testid="palette-nothing"
            className="px-2.5 py-6 text-center text-sm text-muted-foreground"
          >
            {tChrome('nothingFound')}
          </p>
        )}
      </div>
    </>
  );
}

export function CommandPalette(): ReactElement {
  const t = useTranslations('palette');
  const { isOpen, setOpen } = usePaletteStore();
  const { add, dialogs } = useGatewayDialogs();

  return (
    <>
      <Dialog open={isOpen} onOpenChange={setOpen}>
        <DialogPanel
          aria-describedby={undefined}
          data-testid="palette"
          className="top-[12vh] max-h-[min(28rem,76vh)] max-w-xl translate-y-0 gap-0 overflow-hidden p-0"
        >
          <DialogTitle className="sr-only">{t('title')}</DialogTitle>
          <Palette
            onRun={(command) => {
              setOpen(false);
              command.run();
            }}
            addGateway={add}
          />
        </DialogPanel>
      </Dialog>
      {dialogs}
    </>
  );
}
