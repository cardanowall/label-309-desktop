// Saving a backup: the button, and the window behind it.
//
// Whoever wants the identities or the API keys in it proves that the vault is theirs, as
// for a seed: with its passphrase, if it has one, and to the system in any case. The core
// asks for both again, and writes the file.

import { type FormEvent, type ReactElement, useEffect, useRef, useState } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { gatewayNames } from './use-added';
import { CheckRow } from '../check-row';
import { Button } from '../ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '../ui/dialog';
import { Notice } from '../ui/notice';
import { UntilLock } from '../until-lock';
import {
  type NewPassphrase,
  NewPassphraseFields,
  NOTHING_TYPED,
  newPassphraseProblem,
  PassphraseField,
  useFormError,
} from '../vault-fields';
import type { GatewayNameDto } from '../../bindings';
import { commands } from '../../bindings';
import { isOk, settled } from '../../lib/ipc';
import { opensWithPassphrase } from '../../lib/unlock-mode';
import { vaultErrorKey } from '../../lib/vault-errors';
import { useLockStore } from '../../stores/lock-store';
import { useProviderStore } from '../../stores/provider';
import { useToastStore } from '../../stores/toast-store';
import { askToUnlock } from '../../stores/unlock-store';

export function SaveBackup(): ReactElement {
  const t = useTranslations('backup');
  const tVault = useTranslations('vault');
  const [isOpen, setIsOpen] = useState(false);
  // The gateways whose key is not in the backup that was just saved, though the user wanted
  // it to be.
  const [lacking, setLacking] = useState<readonly GatewayNameDto[]>([]);
  const close = (): void => {
    setIsOpen(false);
    setLacking([]);
  };
  return (
    <>
      <Button
        variant="outline"
        size="sm"
        onClick={() => setIsOpen(true)}
        data-testid="backup-save-open"
      >
        {t('saveAction')}
      </Button>
      <Dialog open={isOpen} onOpenChange={(open) => (open ? setIsOpen(true) : close())}>
        <DialogContent closeLabel={tVault('dialogClose')} data-testid="backup-save-dialog">
          {!isOpen ? null : lacking.length > 0 ? (
            <SavedWithout gateways={lacking} onClose={close} />
          ) : (
            <UntilLock>
              <SaveForm
                onSaved={(without) => (without.length > 0 ? setLacking(without) : close())}
              />
            </UntilLock>
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}

function SavedWithout({
  gateways,
  onClose,
}: {
  readonly gateways: readonly GatewayNameDto[];
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('backup');
  const locale = useLocale();
  const names = gatewayNames(gateways, locale);
  return (
    <div className="flex flex-col gap-4">
      <DialogHeader>
        <DialogTitle>{t('saveTitle')}</DialogTitle>
      </DialogHeader>
      <Notice testId="backup-saved-without">
        {t('savedWithoutKeys', { n: gateways.length, names })}
      </Notice>
      <DialogFooter>
        <Button onClick={onClose} autoFocus data-testid="backup-saved-done">
          {t('done')}
        </Button>
      </DialogFooter>
    </div>
  );
}

// Whether the component is still shown, for what goes on after it has gone.
function useIsThere(): { readonly current: boolean } {
  const isThere = useRef(false);
  useEffect(() => {
    isThere.current = true;
    return () => {
      isThere.current = false;
    };
  }, []);
  return isThere;
}

interface Problem {
  // Which of the fields it is about.
  readonly about: 'backup' | 'vault' | null;
  readonly text: string;
}

function SaveForm({
  onSaved,
}: {
  // Called only while this form is there. The user may have left it before the file was
  // written, and have opened another one.
  readonly onSaved: (without: readonly GatewayNameDto[]) => void;
}): ReactElement {
  const t = useTranslations('backup');
  const locale = useLocale();
  const say = useToastStore((s) => s.say);
  const isThere = useIsThere();
  const tVault = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const isVaultOpen = useLockStore((s) => s.unlocked);
  const mode = useLockStore((s) => s.mode);
  const hasIdentities = useLockStore((s) =>
    s.unlocked ? s.identityCount > 0 : (s.vaultStatus?.identity_count ?? 0) > 0,
  );
  const hasVault = useLockStore((s) => s.unlocked || s.vaultStatus?.exists === true);
  const hasKeys = useProviderStore((s) => s.providers.some((gateway) => gateway.has_key));
  // Until it is known what could go in, nothing is saved without it.
  const isVaultKnown = useLockStore((s) => s.hydrated && (s.unlocked || s.vaultStatus !== null));
  const areGatewaysKnown = useProviderStore((s) => s.hydrated);
  const isKnown = isVaultKnown && areGatewaysKnown;
  const [withIdentities, setWithIdentities] = useState(false);
  const [withKeys, setWithKeys] = useState(false);
  const [passphrase, setPassphrase] = useState<NewPassphrase>(NOTHING_TYPED);
  const [vaultPassphrase, setVaultPassphrase] = useState('');
  const [isBusy, setIsBusy] = useState(false);
  const [isDeclined, setIsDeclined] = useState(false);
  const [problem, setProblem] = useState<Problem | null>(null);
  const { errorId, errorLine } = useFormError(problem?.text ?? null);

  const isProven = (withIdentities || withKeys) && opensWithPassphrase(mode);
  const isReady =
    isKnown && passphrase.first.length > 0 && (!isProven || vaultPassphrase.length > 0);

  // What is typed to prove the vault is not kept for when it is needed again.
  const include = (identities: boolean, keys: boolean): void => {
    setWithIdentities(identities);
    setWithKeys(keys);
    if (!identities && !keys) setVaultPassphrase('');
  };

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (isBusy || !isReady) return;
    setIsDeclined(false);
    const unusable = newPassphraseProblem(passphrase);
    setProblem(unusable === null ? null : { about: 'backup', text: tVault(unusable) });
    if (unusable !== null) return;
    setIsBusy(true);
    // The new one stays in the form until the file is written: whoever closes the choice
    // of a place goes on from here.
    const saving = settled(
      commands.saveArchive(
        withIdentities,
        withKeys,
        passphrase.first,
        isProven ? vaultPassphrase : null,
      ),
    );
    setVaultPassphrase('');
    const result = await saving;
    setIsBusy(false);
    if (isOk(result)) {
      const { file_name: name, without_key: without } = result.data;
      if (name === null) return;
      const isWhole = without.length === 0;
      if (isWhole) say({ tone: 'done', text: t('saved', { name }) });
      else if (!isThere.current) {
        const names = gatewayNames(without, locale);
        say({ tone: 'problem', text: t('savedWithoutKeys', { n: without.length, names }) });
      }
      if (isThere.current) onSaved(without);
      return;
    }
    const { code } = result.error;
    if (!isThere.current) {
      // Those who have locked the vault or declined know that nothing was saved.
      if (code === 'save-failed') say({ tone: 'problem', text: t('saveFailed') });
      else if (code !== 'confirmation-denied' && code !== 'locked') {
        say({ tone: 'problem', text: tVault(vaultErrorKey(code)) });
      }
    } else if (code === 'confirmation-denied') setIsDeclined(true);
    else if (code === 'save-failed') setProblem({ about: null, text: t('saveFailed') });
    else {
      const about =
        code === 'passphrase-unusable' ? 'backup' : code === 'wrong-passphrase' ? 'vault' : null;
      setProblem({ about, text: tVault(vaultErrorKey(code)) });
    }
  };

  return (
    <>
      <form
        onSubmit={(event) => void submit(event)}
        className="flex flex-col gap-4"
        data-testid="backup-save-form"
      >
        <DialogHeader>
          <DialogTitle>{t('saveTitle')}</DialogTitle>
          <DialogDescription>{t('saveDescription')}</DialogDescription>
        </DialogHeader>

        {!hasIdentities && !hasKeys ? null : isVaultOpen ? (
          <fieldset className="min-w-0">
            <legend className="mb-1.5 text-sm font-medium text-foreground">{t('also')}</legend>
            <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-3">
              {hasIdentities ? (
                <CheckRow
                  label={t('identities')}
                  hint={t('identitiesHint')}
                  checked={withIdentities}
                  onChange={(on) => include(on, withKeys)}
                  isDisabled={isBusy}
                  testId="backup-with-identities"
                />
              ) : null}
              {hasKeys ? (
                <CheckRow
                  label={t('keys')}
                  hint={t('keysHint')}
                  checked={withKeys}
                  onChange={(on) => include(withIdentities, on)}
                  isDisabled={isBusy}
                  testId="backup-with-keys"
                />
              ) : null}
            </div>
          </fieldset>
        ) : (
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border border-border bg-card px-3 py-2.5">
            <p className="min-w-40 flex-1 text-sm text-pretty text-muted-foreground">
              {t('secretsClosed')}
            </p>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={askToUnlock}
              data-testid="backup-save-unlock"
            >
              {tVault(hasVault ? 'unlockSubmit' : 'createSubmit')}
            </Button>
          </div>
        )}

        <div className="flex flex-col gap-3">
          <NewPassphraseFields
            value={passphrase}
            onChange={setPassphrase}
            label={t('passphraseLabel')}
            isBusy={isBusy}
            errorId={problem?.about === 'backup' ? errorId : undefined}
          />
          <p className="text-xs text-pretty text-muted-foreground">{t('passphraseHint')}</p>
        </div>
        {isProven ? (
          <PassphraseField
            label={t('vaultPassphraseLabel')}
            value={vaultPassphrase}
            onChange={setVaultPassphrase}
            isBusy={isBusy}
            errorId={problem?.about === 'vault' ? errorId : undefined}
            testId="backup-vault-passphrase"
          />
        ) : null}
        {errorLine}
        {isDeclined ? (
          <p role="status" className="text-sm text-muted-foreground">
            {tConfirm('declined')}
          </p>
        ) : null}

        <DialogFooter>
          <Button type="submit" disabled={isBusy || !isReady} data-testid="backup-save-submit">
            {t('saveSubmit')}
          </Button>
        </DialogFooter>
      </form>
    </>
  );
}
