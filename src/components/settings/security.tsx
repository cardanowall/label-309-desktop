// The vault: open or closed, and what opens it.
//
// Nothing closes it by itself, on purpose: only the user does, or the end of the app. The
// screen says so.

import { useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { SettingRow, SettingRows } from './rows';
import { ProtectionDialog, type ProtectionChange } from '../protection-dialog';
import { Button } from '../ui/button';
import { UntilLock } from '../until-lock';
import type { UnlockMode } from '../../bindings';
import { opensWithPassphrase } from '../../lib/unlock-mode';
import { useLockStore } from '../../stores/lock-store';
import { askToUnlock } from '../../stores/unlock-store';

const OPENED_BY = {
  passphrase: 'protectedByPassphrase',
  keychain: 'protectedByKeychain',
  both: 'protectedByBoth',
} as const satisfies Record<UnlockMode, string>;

function VaultRow(): ReactElement | null {
  const t = useTranslations('settings');
  const tVault = useTranslations('vault');
  const tChrome = useTranslations('chrome');
  const isOpen = useLockStore((s) => s.unlocked);
  // Null until it was read.
  const exists = useLockStore((s) => s.vaultStatus?.exists ?? null);
  const lock = useLockStore((s) => s.lock);
  if (!isOpen && exists === null) return null;
  const state = isOpen ? 'open' : exists === true ? 'closed' : 'none';
  const { label, hint, action } = {
    open: {
      label: tVault('isOpen'),
      hint: t('vaultOpenHint'),
      action: tChrome('lockAction'),
    },
    closed: {
      label: tVault('isClosed'),
      hint: tVault('lockedCalloutBody'),
      action: tChrome('unlockAction'),
    },
    none: { label: t('vaultNone'), hint: t('vaultNoneHint'), action: tVault('createSubmit') },
  }[state];
  return (
    <SettingRow label={label} hint={hint} testId="settings-vault" data={{ 'data-state': state }}>
      <Button
        variant={isOpen ? 'outline' : 'default'}
        size="sm"
        onClick={() => (isOpen ? void lock() : askToUnlock())}
        data-testid="settings-vault-action"
      >
        {action}
      </Button>
    </SettingRow>
  );
}

function ProtectionRow(): ReactElement | null {
  const tVault = useTranslations('vault');
  const isOpen = useLockStore((s) => s.unlocked);
  const openMode = useLockStore((s) => s.mode);
  const closedMode = useLockStore((s) => s.vaultStatus?.mode ?? null);
  const [change, setChange] = useState<ProtectionChange | null>(null);
  const mode = openMode ?? closedMode;
  if (mode === null) return null;
  return (
    <SettingRow
      label={tVault('protectionHeading')}
      hint={isOpen ? tVault(OPENED_BY[mode]) : tVault('protectionLockedNote')}
      testId="settings-protection"
      data={{ 'data-mode': mode }}
    >
      {opensWithPassphrase(mode) ? (
        <Button
          variant="outline"
          size="sm"
          onClick={() => setChange('passphrase')}
          disabled={!isOpen}
          data-testid="settings-change-passphrase"
        >
          {tVault('changePassphrase')}
        </Button>
      ) : null}
      <Button
        variant="outline"
        size="sm"
        onClick={() => setChange('mode')}
        disabled={!isOpen}
        data-testid="settings-change-mode"
      >
        {tVault('changeMode')}
      </Button>
      <ProtectionDialog change={change} current={mode} onClose={() => setChange(null)} />
    </SettingRow>
  );
}

export function SecuritySettings(): ReactElement {
  return (
    <SettingRows>
      <VaultRow />
      <UntilLock>
        <ProtectionRow />
      </UntilLock>
    </SettingRows>
  );
}
