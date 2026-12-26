// The change of what opens the vault: another passphrase, or another way.
//
// Whoever has the computer with the vault open must not be able to take the vault over,
// so the passphrase is asked for again if there is one, and the system asks the user to
// confirm in any case. Both happen in the core.

import { type FormEvent, type ReactElement, useState } from 'react';
import { useTranslations } from 'use-intl';

import type { UnlockMode } from '../bindings';
import { isOk } from '../lib/ipc';
import { opensWithPassphrase } from '../lib/unlock-mode';
import { vaultErrorKey, type VaultErrorKey } from '../lib/vault-errors';
import { useLockStore } from '../stores/lock-store';
import { useToastStore } from '../stores/toast-store';
import { Button } from './ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import {
  ModePicker,
  type NewPassphrase,
  NewPassphraseFields,
  type NewPassphraseProblem,
  NOTHING_TYPED,
  newPassphraseProblem,
  PassphraseField,
  useFormError,
} from './vault-fields';

export type ProtectionChange = 'passphrase' | 'mode';

export function ProtectionDialog({
  change,
  current,
  onClose,
}: {
  // What is being changed, or null while nothing is.
  readonly change: ProtectionChange | null;
  readonly current: UnlockMode;
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('vault');
  const say = useToastStore((s) => s.say);
  return (
    <Dialog open={change !== null} onOpenChange={onClose}>
      <DialogContent closeLabel={t('dialogClose')} data-testid="protection-dialog">
        {change === null ? null : (
          <ChangeForm
            change={change}
            current={current}
            onChanged={() => {
              onClose();
              say({ tone: 'done', text: t('protectionChanged') });
            }}
          />
        )}
      </DialogContent>
    </Dialog>
  );
}

function ChangeForm({
  change,
  current,
  onChanged,
}: {
  readonly change: ProtectionChange;
  readonly current: UnlockMode;
  readonly onChanged: () => void;
}): ReactElement {
  const t = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const changeProtection = useLockStore((s) => s.changeProtection);
  const [mode, setMode] = useState(current);
  const [currentPassphrase, setCurrentPassphrase] = useState('');
  const [newPassphrase, setNewPassphrase] = useState<NewPassphrase>(NOTHING_TYPED);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<NewPassphraseProblem | VaultErrorKey | null>(null);
  const [isDeclined, setIsDeclined] = useState(false);
  const { errorId, errorLine } = useFormError(problem === null ? null : t(problem));

  // The vault keeps its passphrase through a change of the way, if it has one.
  const isProven = opensWithPassphrase(current);
  const isChosen = change === 'passphrase' || (opensWithPassphrase(mode) && !isProven);
  const isReady =
    (change === 'passphrase' || mode !== current) && (!isProven || currentPassphrase.length > 0);
  const isAboutNew = problem === 'passphraseTooShort' || problem === 'passphraseMismatch';

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (busy || !isReady) return;
    setIsDeclined(false);
    const unusable = isChosen ? newPassphraseProblem(newPassphrase) : null;
    setProblem(unusable);
    if (unusable !== null) return;
    setBusy(true);
    const changing = changeProtection(
      mode,
      isProven ? currentPassphrase : null,
      isChosen ? newPassphrase.first : null,
    );
    setCurrentPassphrase('');
    setNewPassphrase(NOTHING_TYPED);
    const result = await changing;
    setBusy(false);
    if (isOk(result)) onChanged();
    else if (result.error.code === 'confirmation-denied') setIsDeclined(true);
    else setProblem(vaultErrorKey(result.error.code));
  };

  return (
    <form
      onSubmit={(event) => void submit(event)}
      className="flex flex-col gap-4"
      data-testid="protection-form"
    >
      <DialogHeader>
        <DialogTitle>{t(change === 'passphrase' ? 'changePassphrase' : 'changeMode')}</DialogTitle>
        <DialogDescription>{t('changeDescription')}</DialogDescription>
      </DialogHeader>

      {change === 'mode' ? (
        <ModePicker
          mode={mode}
          onChange={(next) => {
            setMode(next);
            setNewPassphrase(NOTHING_TYPED);
            setProblem(null);
          }}
          label={t('changeMode')}
          disabled={busy}
        />
      ) : null}
      {isProven ? (
        <PassphraseField
          autoFocus={change === 'passphrase'}
          isBusy={busy}
          label={t('currentPassphraseLabel')}
          value={currentPassphrase}
          onChange={setCurrentPassphrase}
          errorId={isAboutNew ? undefined : errorId}
          testId="vault-current-passphrase"
        />
      ) : null}
      {isChosen ? (
        <NewPassphraseFields
          value={newPassphrase}
          onChange={setNewPassphrase}
          label={t('newPassphraseLabel')}
          isBusy={busy}
          errorId={isProven && !isAboutNew ? undefined : errorId}
        />
      ) : null}
      {errorLine}
      {isDeclined ? (
        <p role="status" className="text-sm text-muted-foreground">
          {tConfirm('declined')}
        </p>
      ) : null}

      <DialogFooter>
        <Button type="submit" disabled={busy || !isReady} data-testid="protection-submit">
          {t('changeSubmit')}
        </Button>
      </DialogFooter>
    </form>
  );
}
