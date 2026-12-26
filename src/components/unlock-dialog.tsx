// The way to an open vault, from whatever state it is in:
//
//   - there is none: create one, protected by a passphrase, the keychain or both;
//   - it is there: open it with what it says it can be opened with. Nothing vouches for
//     that before it is open, so the core may refuse, and says why;
//   - it is older than the one last opened on this device, or that cannot be told: open
//     it only when the user says so, since identities may be missing from it;
//   - it cannot be opened (damaged, its passphrase forgotten, its key gone from the
//     keychain): put it aside, which deletes nothing, and create a new one.
//
// The window closes by itself once the vault is open, however it was opened.

import { KeyRound, ShieldCheck } from 'lucide-react';
import { type FormEvent, type ReactElement, useEffect, useRef, useState } from 'react';
import { useTranslations } from 'use-intl';

import { commands } from '../bindings';
import type { IpcErrorCode, UnlockMode } from '../bindings';
import { isOk, settled } from '../lib/ipc';
import { opensWithKeychain, opensWithPassphrase } from '../lib/unlock-mode';
import { vaultErrorKey } from '../lib/vault-errors';
import { useLockStore } from '../stores/lock-store';
import { useUnlockStore } from '../stores/unlock-store';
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

// There once in the window. Whoever needs an open vault asks for it with `askToUnlock`.
export function UnlockDialog(): ReactElement {
  const t = useTranslations('vault');
  const { isOpen, setOpen } = useUnlockStore();
  const unlocked = useLockStore((s) => s.unlocked);
  const refreshVaultStatus = useLockStore((s) => s.refreshVaultStatus);

  useEffect(() => {
    if (isOpen) void refreshVaultStatus();
  }, [isOpen, refreshVaultStatus]);

  useEffect(() => {
    if (isOpen && unlocked) setOpen(false);
  }, [isOpen, unlocked, setOpen]);

  return (
    <Dialog open={isOpen} onOpenChange={setOpen}>
      <DialogContent closeLabel={t('dialogClose')} data-testid="unlock-dialog">
        {/* Taken away when closed, and what was typed with it. */}
        {isOpen ? <UnlockDialogBody /> : null}
      </DialogContent>
    </Dialog>
  );
}

function UnlockDialogBody(): ReactElement {
  const t = useTranslations('vault');
  const vault = useLockStore((s) => s.vaultStatus);
  // A lock takes away what was typed before it.
  const locks = useLockStore((s) => s.locks);
  // Why the vault cannot be opened, once that is known or the user says so.
  const [givenUp, setGivenUp] = useState<IpcErrorCode | 'by-the-user' | null>(null);

  if (vault !== null && !vault.exists) return <CreateVaultForm key={locks} locks={locks} />;
  switch (vault?.problem ?? null) {
    case 'damaged':
      return <PutAsideForm reason={t('vaultCorrupt')} />;
    case 'newer-format':
      return <CannotOpen reason={t('newerFormat')} />;
    case 'unreadable':
      return <CannotOpen reason={t('unreadable')} />;
    case null:
      break;
  }
  if (givenUp !== null) {
    return (
      <PutAsideForm
        reason={givenUp === 'by-the-user' ? null : t(vaultErrorKey(givenUp))}
        onBack={() => setGivenUp(null)}
      />
    );
  }
  return <UnlockForm key={locks} locks={locks} mode={vault?.mode ?? null} onGiveUp={setGivenUp} />;
}

// ─── Open the vault ──────────────────────────────────────────────────────────

function UnlockForm({
  locks,
  mode,
  onGiveUp,
}: {
  // How many locks there were when the form came up. One that comes later, also while the
  // system is asking the user something, is their last word.
  readonly locks: number;
  // Null as long as it is not known, and then every way is offered.
  readonly mode: UnlockMode | null;
  readonly onGiveUp: (reason: IpcErrorCode | 'by-the-user') => void;
}): ReactElement {
  const t = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const unlockPassphrase = useLockStore((s) => s.unlockPassphrase);
  const unlockKeychain = useLockStore((s) => s.unlockKeychain);
  const refreshVaultStatus = useLockStore((s) => s.refreshVaultStatus);
  const [passphrase, setPassphrase] = useState('');
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<IpcErrorCode | null>(null);
  const [isDeclined, setIsDeclined] = useState(false);
  // Whether the user takes the vault that was refused, and has yet to open it.
  const [isAccepted, setIsAccepted] = useState(false);
  const passphraseRef = useRef<HTMLInputElement | null>(null);
  const { errorId, errorLine } = useFormError(refused === null ? null : t(vaultErrorKey(refused)));

  const isAboutPassphrase = refused === 'wrong-passphrase' || refused === 'passphrase-required';
  const byPassphrase = mode === null || opensWithPassphrase(mode);
  const byKeychain = mode === null || opensWithKeychain(mode);

  // Runs one attempt at a time and takes in what it was refused for.
  const attempt = async (open: () => Promise<IpcErrorCode | null>): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setRefused(null);
    setIsDeclined(false);
    setIsAccepted(false);
    const code = await open();
    setBusy(false);
    const isLost =
      code === 'vault-corrupt' || (code === 'device-key-missing' && !opensWithPassphrase(mode));
    if (code !== null && isLost) onGiveUp(code);
    else setRefused(code);
    // It is not what it was taken for: look again.
    if (code === 'no-vault' || code === 'vault-newer-format' || code === 'passphrase-required') {
      void refreshVaultStatus();
    }
  };

  const withPassphrase = async (): Promise<IpcErrorCode | null> => {
    const opening = unlockPassphrase(passphrase, locks);
    setPassphrase('');
    const result = await opening;
    return isOk(result) ? null : result.error.code;
  };

  const withKeychain = async (): Promise<IpcErrorCode | null> => {
    const result = await unlockKeychain(locks);
    return isOk(result) ? null : result.error.code;
  };

  // The system asks the user whether to open the vault all the same. After a yes the
  // keychain opens it if it can. The passphrase is not here any more: it is typed again.
  // A keychain that could not tell the revision has not let the app in. The passphrase does
  // without it, so the user is not asked about the keychain once more.
  const accept = async (): Promise<IpcErrorCode | null> => {
    const result = await settled(commands.acceptRefusedVault());
    if (!isOk(result)) {
      if (result.error.code !== 'confirmation-denied') return result.error.code;
      setIsDeclined(true);
      return refused;
    }
    const isShut = refused === 'revision-unknown' && opensWithPassphrase(mode);
    if (opensWithKeychain(mode) && !isShut) {
      const code = await withKeychain();
      if (code === null || !opensWithPassphrase(mode)) return code;
    }
    setIsAccepted(true);
    passphraseRef.current?.focus();
    return null;
  };

  return (
    <div className="flex flex-col gap-4" data-testid="unlock-form">
      <DialogHeader>
        <DialogTitle>{t('unlockTitle')}</DialogTitle>
        <DialogDescription>{t('unlockDescription')}</DialogDescription>
      </DialogHeader>

      {errorLine}
      {refused === 'rollback-detected' || refused === 'revision-unknown' ? (
        <Button
          variant="outline"
          onClick={() => void attempt(accept)}
          disabled={busy}
          data-testid="unlock-accept"
        >
          {t(refused === 'rollback-detected' ? 'acceptOlder' : 'acceptUnknown')}
        </Button>
      ) : null}
      {isAccepted ? (
        <p role="status" className="text-sm text-foreground">
          {t('acceptedTypeAgain')}
        </p>
      ) : null}
      {isDeclined ? (
        <p role="status" className="text-sm text-muted-foreground">
          {tConfirm('declined')}
        </p>
      ) : null}

      {byKeychain ? (
        <Button
          variant="outline"
          onClick={() => void attempt(withKeychain)}
          disabled={busy}
          data-testid="unlock-keychain"
        >
          <ShieldCheck aria-hidden="true" />
          <span>{t('keychainUnlock')}</span>
        </Button>
      ) : null}

      {byPassphrase ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (passphrase.length > 0) void attempt(withPassphrase);
          }}
          className="flex flex-col gap-3"
        >
          <PassphraseField
            autoFocus
            fieldRef={passphraseRef}
            isBusy={busy}
            label={t('passphraseLabel')}
            value={passphrase}
            onChange={setPassphrase}
            errorId={isAboutPassphrase ? errorId : undefined}
            testId="unlock-passphrase-input"
          />
          <DialogFooter>
            <Button type="submit" disabled={busy || passphrase.length === 0}>
              <KeyRound aria-hidden="true" />
              <span>{t('unlockSubmit')}</span>
            </Button>
          </DialogFooter>
        </form>
      ) : null}

      <Button
        variant="ghost"
        size="sm"
        className="-ml-3 self-start text-muted-foreground"
        onClick={() => onGiveUp('by-the-user')}
        disabled={busy}
        data-testid="unlock-give-up"
      >
        {t('cannotUnlock')}
      </Button>
    </div>
  );
}

// ─── A vault that cannot be opened ───────────────────────────────────────────

// Nothing the app can do about it: the reason, and another look for when the user has
// seen to it.
function CannotOpen({ reason }: { readonly reason: string }): ReactElement {
  const t = useTranslations('vault');
  const refreshVaultStatus = useLockStore((s) => s.refreshVaultStatus);
  return (
    <div className="flex flex-col gap-4" data-testid="vault-cannot-open">
      <DialogHeader>
        <DialogTitle>{t('cannotOpenTitle')}</DialogTitle>
        <DialogDescription>{reason}</DialogDescription>
      </DialogHeader>
      <DialogFooter>
        <Button onClick={() => void refreshVaultStatus()} data-testid="vault-look-again">
          {t('lookAgain')}
        </Button>
      </DialogFooter>
    </div>
  );
}

// Puts the vault file aside. When it is out of the way there is no vault, and the window
// goes on to create one.
function PutAsideForm({
  reason,
  onBack,
}: {
  // What is wrong with the vault; null if only the user cannot open it.
  readonly reason: string | null;
  readonly onBack?: () => void;
}): ReactElement {
  const t = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const moveAside = useLockStore((s) => s.putAside);
  const refreshVaultStatus = useLockStore((s) => s.refreshVaultStatus);
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<IpcErrorCode | null>(null);
  const isDeclined = refused === 'confirmation-denied';
  const { errorLine } = useFormError(
    refused === null || isDeclined ? null : t(vaultErrorKey(refused)),
  );

  const putAside = async (): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setRefused(null);
    const result = await moveAside();
    setBusy(false);
    if (isOk(result)) return;
    setRefused(result.error.code);
    // It may be open by now, or gone.
    void refreshVaultStatus();
  };

  return (
    <div className="flex flex-col gap-4" data-testid="vault-put-aside">
      <DialogHeader>
        <DialogTitle>{t('newVaultTitle')}</DialogTitle>
        {reason !== null ? <DialogDescription>{reason}</DialogDescription> : null}
      </DialogHeader>
      <p className="text-sm text-muted-foreground">{t('putAsideBody')}</p>
      {errorLine}
      {isDeclined ? (
        <p role="status" className="text-sm text-muted-foreground">
          {tConfirm('declined')}
        </p>
      ) : null}
      <DialogFooter>
        {onBack !== undefined ? (
          <Button variant="ghost" onClick={onBack} disabled={busy} data-testid="vault-back">
            {t('back')}
          </Button>
        ) : null}
        <Button
          onClick={() => void putAside()}
          disabled={busy}
          data-testid="vault-put-aside-submit"
        >
          {t('putAside')}
        </Button>
      </DialogFooter>
    </div>
  );
}

// ─── Create a vault ──────────────────────────────────────────────────────────

function CreateVaultForm({
  locks,
}: {
  // As in the form that opens a vault.
  readonly locks: number;
}): ReactElement {
  const t = useTranslations('vault');
  const createVault = useLockStore((s) => s.createVault);
  const refreshVaultStatus = useLockStore((s) => s.refreshVaultStatus);
  const [mode, setMode] = useState<UnlockMode>('passphrase');
  const [passphrase, setPassphrase] = useState<NewPassphrase>(NOTHING_TYPED);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<
    NewPassphraseProblem | ReturnType<typeof vaultErrorKey> | null
  >(null);
  const { errorId, errorLine } = useFormError(problem === null ? null : t(problem));
  const isPassphraseNeeded = opensWithPassphrase(mode);

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (busy) return;
    const unusable = isPassphraseNeeded ? newPassphraseProblem(passphrase) : null;
    setProblem(unusable);
    if (unusable !== null) return;
    setBusy(true);
    const creating = createVault(mode, isPassphraseNeeded ? passphrase.first : null, locks);
    setPassphrase(NOTHING_TYPED);
    const result = await creating;
    setBusy(false);
    if (isOk(result)) return;
    setProblem(vaultErrorKey(result.error.code));
    if (result.error.code === 'vault-exists') void refreshVaultStatus();
  };

  return (
    <form
      onSubmit={(event) => void submit(event)}
      className="flex flex-col gap-4"
      data-testid="create-vault-form"
    >
      <DialogHeader>
        <DialogTitle>{t('createTitle')}</DialogTitle>
        <DialogDescription>{t('createDescription')}</DialogDescription>
      </DialogHeader>

      <ModePicker
        mode={mode}
        onChange={(next) => {
          setMode(next);
          if (!opensWithPassphrase(next)) setPassphrase(NOTHING_TYPED);
          setProblem(null);
        }}
        label={t('createTitle')}
        disabled={busy}
      />
      {isPassphraseNeeded ? (
        <NewPassphraseFields
          value={passphrase}
          onChange={setPassphrase}
          label={t('passphraseLabel')}
          isBusy={busy}
          errorId={errorId}
        />
      ) : null}
      {errorLine}

      <DialogFooter>
        <Button type="submit" disabled={busy} data-testid="create-vault-submit">
          <ShieldCheck aria-hidden="true" />
          <span>{t('createSubmit')}</span>
        </Button>
      </DialogFooter>
    </form>
  );
}
