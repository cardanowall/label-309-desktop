// Who the user is in this app, at the top of the sidebar: the identity new records are
// published as, the others to change to, and the vault that holds them.
//
// While the vault is closed the names of the identities are not known: they are secret
// and stay in the core. The list then shows the fingerprints, which are public, and a
// number for each.

import { ChevronsUpDown, Lock, LockOpen, UserCog } from 'lucide-react';
import type { ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Fingerprint } from './fingerprint';
import { Button } from './ui/button';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from './ui/dropdown-menu';
import { useIdentitiesQuery } from '../hooks/use-identities';
import { useIdentityLabels } from '../hooks/use-identity-labels';
import { shortcutLabel } from '../lib/platform';
import {
  activeIdentityOf,
  useActiveIdentityStore,
  useActiveIdentitySync,
} from '../stores/active-identity-store';
import { useLockStore } from '../stores/lock-store';
import { useRouteStore } from '../stores/route-store';
import { askToUnlock } from '../stores/unlock-store';

export function IdentityMenu(): ReactElement | null {
  const t = useTranslations('identity');
  const tVault = useTranslations('vault');
  const tChrome = useTranslations('chrome');
  const unlocked = useLockStore((s) => s.unlocked);
  const lock = useLockStore((s) => s.lock);
  const vaultExists = useLockStore((s) => s.vaultStatus?.exists === true);
  const autoUnlocking = useLockStore((s) => s.autoUnlocking);
  const navigate = useRouteStore((s) => s.navigate);

  const { data: identities = [], isError } = useIdentitiesQuery();
  const { nameFor } = useIdentityLabels();
  // This is the one place that keeps the choice valid when the identities change.
  useActiveIdentitySync(identities);
  const activeIdentityId = useActiveIdentityStore((s) => s.activeIdentityId);
  const setActiveIdentity = useActiveIdentityStore((s) => s.setActiveIdentity);
  const active = activeIdentityOf(identities, activeIdentityId);
  // That they could not be read does not mean that there are none.
  const nobody = isError ? t('unreadable') : t('nobody');
  const nameOf = (id: string): string =>
    nameFor(
      id,
      identities.findIndex((one) => one.identity_id === id),
    );

  // Before there is a vault, and until it is known whether there is one, there is nobody
  // to name. The first steps are in the navigation below.
  if (!vaultExists && !unlocked) return null;

  return (
    <div className="flex flex-col gap-2">
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            data-testid="identity-menu"
            data-lock-state={unlocked ? 'unlocked' : 'locked'}
            aria-label={t('menuLabel', {
              name: active === null ? nobody : nameOf(active.identity_id),
            })}
            className="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-foreground/6 data-[state=open]:bg-foreground/6"
          >
            {active === null ? (
              <span
                aria-hidden="true"
                className="flex size-8 shrink-0 items-center justify-center rounded-md bg-foreground/6 text-muted-foreground"
              >
                <UserCog size={16} />
              </span>
            ) : (
              <span data-testid="active-identity-avatar" className="shrink-0">
                <Fingerprint value={active.fingerprint} size={32} decorative />
              </span>
            )}
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="truncate text-sm font-semibold" data-testid="active-identity-name">
                {active === null ? nobody : nameOf(active.identity_id)}
              </span>
              <span className="flex items-center gap-1 text-xs text-muted-foreground">
                {unlocked ? (
                  <LockOpen size={12} aria-hidden="true" className="shrink-0" />
                ) : (
                  <Lock size={12} aria-hidden="true" className="shrink-0" />
                )}
                <span className="truncate" role="status">
                  {unlocked ? tVault('isOpen') : tVault('isClosed')}
                </span>
              </span>
            </span>
            <ChevronsUpDown
              size={14}
              aria-hidden="true"
              className="shrink-0 text-muted-foreground"
            />
          </button>
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          className="w-(--radix-dropdown-menu-trigger-width) min-w-64"
        >
          {identities.length === 0 ? null : (
            <>
              <DropdownMenuLabel>{t('publishAs')}</DropdownMenuLabel>
              <DropdownMenuRadioGroup
                value={active?.identity_id ?? ''}
                onValueChange={setActiveIdentity}
                className="max-h-72 overflow-y-auto"
              >
                {identities.map((identity) => (
                  <DropdownMenuRadioItem
                    key={identity.identity_id}
                    value={identity.identity_id}
                    data-testid={`identity-choice-${identity.identity_id}`}
                  >
                    <Fingerprint
                      value={identity.fingerprint}
                      size={20}
                      className="shrink-0"
                      decorative
                    />
                    <span className="min-w-0 flex-1 truncate">{nameOf(identity.identity_id)}</span>
                    {identity.archived ? (
                      <span className="shrink-0 text-xs text-muted-foreground">
                        {t('archivedBadge')}
                      </span>
                    ) : null}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
              <DropdownMenuSeparator />
            </>
          )}
          <DropdownMenuItem onSelect={() => navigate('identities')}>
            <UserCog aria-hidden="true" />
            {t('manage')}
          </DropdownMenuItem>
          {unlocked ? (
            <DropdownMenuItem onSelect={() => void lock()} data-testid="lock-vault">
              <Lock aria-hidden="true" />
              {tChrome('lockAction')}
              <DropdownMenuShortcut>{shortcutLabel('L')}</DropdownMenuShortcut>
            </DropdownMenuItem>
          ) : (
            <DropdownMenuItem onSelect={askToUnlock}>
              <LockOpen aria-hidden="true" />
              {tChrome('unlockAction')}
            </DropdownMenuItem>
          )}
        </DropdownMenuContent>
      </DropdownMenu>

      {/* A closed vault finds no messages and publishes nothing, so it says so and offers
          the way out. While the keychain is about to open it by itself, there is nothing
          to do. */}
      {unlocked || autoUnlocking ? null : (
        <div
          data-testid="locked-callout"
          className="flex flex-col gap-2 rounded-lg bg-warning/12 p-2.5"
        >
          <p className="text-xs text-foreground">{tVault('lockedCalloutBody')}</p>
          <Button size="sm" onClick={askToUnlock} data-testid="unlock-trigger">
            <LockOpen aria-hidden="true" />
            {tChrome('unlockAction')}
          </Button>
        </div>
      )}
    </div>
  );
}
