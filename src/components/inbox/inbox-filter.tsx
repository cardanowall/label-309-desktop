// What of the Inbox is listed: a menu to choose it from, and a line over the list that
// says so while it is not everything.

import { ListFilter } from 'lucide-react';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { IdentityName } from '../../hooks/use-names';
import { useInboxStore, type InboxScope } from '../../stores/inbox-store';
import { FilterLine } from '../filter-line';
import { Fingerprint } from '../fingerprint';
import { Button } from '../ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../ui/dropdown-menu';

const SCOPES = [
  ['inbox', 'scopeInbox'],
  ['unread', 'scopeUnread'],
  ['dismissed', 'scopeDismissed'],
  ['blocked', 'scopeBlocked'],
] as const satisfies ReadonlyArray<readonly [InboxScope, string]>;

// The value of the item that stands for all the identities.
const EVERY = 'every';

export function InboxFilterMenu({
  identities,
}: {
  readonly identities: readonly IdentityName[];
}): ReactElement {
  const t = useTranslations('inbox');
  const { scope, setScope, activeIdentityId, setActiveIdentity } = useInboxStore();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t('filter')}
          title={t('filter')}
          data-testid="inbox-filter"
        >
          <ListFilter aria-hidden="true" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="max-h-[70vh] max-w-72 overflow-y-auto">
        <DropdownMenuRadioGroup
          value={scope}
          onValueChange={(chosen) => void setScope(chosen as InboxScope)}
        >
          {SCOPES.map(([value, label]) => (
            <DropdownMenuRadioItem key={value} value={value} data-testid={`inbox-scope-${value}`}>
              {t(label)}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
        {/* The blocked senders are those of all the identities. */}
        {identities.length > 1 && scope !== 'blocked' ? (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuRadioGroup
              value={activeIdentityId ?? EVERY}
              onValueChange={(chosen) => void setActiveIdentity(chosen === EVERY ? null : chosen)}
            >
              <DropdownMenuRadioItem value={EVERY} data-testid="inbox-for-everyone">
                {t('filterAll')}
              </DropdownMenuRadioItem>
              {identities.map((one) => (
                <DropdownMenuRadioItem
                  key={one.id}
                  value={one.id}
                  data-testid={`inbox-for-${one.id}`}
                >
                  <Fingerprint value={one.key} size={20} className="shrink-0" decorative />
                  <span className="truncate">{one.name}</span>
                </DropdownMenuRadioItem>
              ))}
            </DropdownMenuRadioGroup>
          </>
        ) : null}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

export function InboxFilterLine({
  identities,
}: {
  readonly identities: readonly IdentityName[];
}): ReactElement | null {
  const t = useTranslations('inbox');
  const { scope, setScope, activeIdentityId, setActiveIdentity } = useInboxStore();
  const chosen = SCOPES.find(([value]) => value === scope)!;
  // It counts also when nobody knows it any more, for another vault has been opened.
  const isForOne = scope !== 'blocked' && activeIdentityId !== null;
  if (scope === 'inbox' && !isForOne) return null;
  const name = identities.find((one) => one.id === activeIdentityId)?.name;
  const said = [
    scope === 'inbox' ? null : t(chosen[1]),
    isForOne ? (name ?? t('filterUnknownIdentity')) : null,
  ];
  return (
    <FilterLine
      text={said.filter((part) => part !== null).join(' · ')}
      resetLabel={t('filterReset')}
      onReset={() => {
        if (isForOne) void setActiveIdentity(null);
        if (scope !== 'inbox') void setScope('inbox');
      }}
      testId="inbox-filtered"
    />
  );
}
