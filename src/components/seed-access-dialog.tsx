// The seed reveal / export ceremony.
//
// Showing or exporting an identity seed RE-AUTHENTICATES to whatever locks the
// vault, even while it is unlocked, so a bystander at an already-unlocked app
// cannot exfiltrate a seed:
//
//   • A passphrase-backed vault (passphrase or both) re-enters the passphrase,
//     which the core verifies before the seed is ever touched. The passphrase
//     lives ONLY in this component's local state until it is sent or the dialog
//     closed: forwarded by value to the command, never written to a store, a
//     prop, or persisted webview state.
//   • A keychain-only vault has no passphrase to prove — its keychain unlock is
//     silent, so there is no second interactive factor. The reveal/export is
//     gated by the NATIVE confirmation the core fires core-side; the dialog shows
//     no passphrase field and forwards no passphrase.
//
// What opens the vault is told by the core of the open vault (`mode` of the lock store),
// so the dialog can never be tricked into hiding the passphrase
// field for a passphrase-backed vault — and even if it were, the core re-checks
// and refuses.
//
// SECRETS: `reveal_seed` returns the seed bech32 string (the one deliberate
// seed-to-webview path) for the transient reveal view; it is held only in this
// component's local state, masked behind a press-and-hold affordance, and cleared
// on close. `export_seed_to_file` writes the seed to a user-picked file via the
// NATIVE save dialog (path chosen core-side) and returns only a basename.

import { Check, Copy, Eye, KeyRound } from 'lucide-react';
import { type FormEvent, type ReactElement, useCallback, useState } from 'react';
import { useTranslations } from 'use-intl';

import { useCopySeed } from '../hooks/use-copy-seed';
import { commands } from '../bindings';
import { type CommandResult, isOk, settled } from '../lib/ipc';
import { opensWithPassphrase } from '../lib/unlock-mode';
import { useLockStore } from '../stores/lock-store';
import { Button } from './ui/button';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { Input } from './ui/input';

export interface SeedAccessDialogProps {
  readonly identityId: string;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

// The dialog body is keyed on `open` (remounted on each open) so its local secret
// state — any entered passphrase and any revealed seed — is freshly empty every
// time and never reused across opens.
export function SeedAccessDialog({
  identityId,
  open,
  onOpenChange,
}: SeedAccessDialogProps): ReactElement {
  const tVault = useTranslations('vault');
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={tVault('dialogClose')} data-testid="seed-access-dialog">
        {open ? (
          <SeedAccessBody identityId={identityId} onClose={() => onOpenChange(false)} />
        ) : null}
      </DialogContent>
    </Dialog>
  );
}

type Phase =
  // Collecting the passphrase (or, keychain-only, offering reveal/export directly).
  | { kind: 'gate' }
  // The seed was revealed; show the transient reveal view.
  | { kind: 'revealed'; seed: string };

function SeedAccessBody({
  identityId,
  onClose,
}: {
  readonly identityId: string;
  readonly onClose: () => void;
}): ReactElement {
  const [phase, setPhase] = useState<Phase>({ kind: 'gate' });
  // The authenticated protector mode. A passphrase-backed vault re-authenticates
  // with the passphrase; a keychain-only vault reveals behind the native confirm.
  const hasPassphrase = useLockStore((s) => opensWithPassphrase(s.mode));

  if (phase.kind === 'revealed') {
    return <RevealedSeed seed={phase.seed} onClose={onClose} />;
  }
  return (
    <GateForm
      identityId={identityId}
      hasPassphrase={hasPassphrase}
      onRevealed={(seed) => setPhase({ kind: 'revealed', seed })}
      onClose={onClose}
    />
  );
}

// The reveal/export gate. For a passphrase-backed vault it collects the passphrase
// and forwards it; for a keychain-only vault it forwards no passphrase and the
// native confirm is the sole gate.
function GateForm({
  identityId,
  hasPassphrase,
  onRevealed,
  onClose,
}: {
  readonly identityId: string;
  readonly hasPassphrase: boolean;
  readonly onRevealed: (seed: string) => void;
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('identity');
  const tVault = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const [passphrase, setPassphrase] = useState('');
  // Error/note hold semantic tokens, never a translated string, so a locale swap
  // re-renders the message correctly.
  const [error, setError] = useState<'wrong-passphrase' | 'generic' | null>(null);
  const [busy, setBusy] = useState(false);
  // The single neutral status slot: the export receipt (with its basename), or the
  // calm acknowledgement of a declined native confirm. Never an error.
  const [note, setNote] = useState<
    { kind: 'declined' } | { kind: 'exported'; basename: string } | null
  >(null);

  // A keychain-only vault forwards no passphrase; a passphrase vault forwards the
  // typed one. The keychain-only path needs no typed input to enable its actions.
  const ready = !hasPassphrase || passphrase.length > 0;
  // The passphrase argument the command receives: the typed value for a
  // passphrase-backed vault, or null for a keychain-only vault.
  const passphraseArg = hasPassphrase ? passphrase : null;

  // The native confirm + the (Argon2id) passphrase verify both run core-side; map
  // the typed error to an inline token. A declined native confirm is the user's
  // own cancel: acknowledge it neutrally (silence after the OS dialog closes reads
  // as a hang).
  const handleError = useCallback((code: string): void => {
    if (code === 'confirmation-denied') {
      setNote({ kind: 'declined' });
      return;
    }
    setError(code === 'wrong-passphrase' ? 'wrong-passphrase' : 'generic');
  }, []);

  // Waits for a command that has the passphrase by now, so nothing of it stays here.
  const asked = useCallback(
    async <T,>(command: Promise<CommandResult<T>>): Promise<CommandResult<T>> => {
      setPassphrase('');
      setBusy(true);
      setError(null);
      setNote(null);
      const result = await settled(command);
      setBusy(false);
      return result;
    },
    [],
  );

  const reveal = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (busy || !ready) return;
      const result = await asked(commands.revealSeed(identityId, passphraseArg));
      if (isOk(result)) onRevealed(result.data.seed);
      else handleError(result.error.code);
    },
    [busy, ready, passphraseArg, identityId, asked, onRevealed, handleError],
  );

  const exportFile = useCallback(async () => {
    if (busy || !ready) return;
    const result = await asked(commands.exportSeedToFile(identityId, passphraseArg));
    if (!isOk(result)) handleError(result.error.code);
    // Whoever cancelled the choice of a file knows that nothing was written.
    else if (result.data.written) {
      setNote({ kind: 'exported', basename: result.data.path_basename });
    }
  }, [busy, ready, passphraseArg, identityId, asked, handleError]);

  const errorText =
    error === null
      ? null
      : error === 'wrong-passphrase'
        ? t('seedWrongPassphrase')
        : tVault('genericError');
  const noteText =
    note === null
      ? null
      : note.kind === 'declined'
        ? tConfirm('declined')
        : t('seedExported', { basename: note.basename });

  return (
    <form onSubmit={reveal} className="flex flex-col gap-4" data-testid="seed-access-gate">
      <DialogHeader>
        <DialogTitle>{t('seedAccessTitle')}</DialogTitle>
        <DialogDescription>
          {hasPassphrase ? t('seedAccessDescription') : t('seedAccessDescriptionNoPassphrase')}
        </DialogDescription>
      </DialogHeader>

      {hasPassphrase ? (
        <label className="flex flex-col gap-1.5 text-sm">
          <span className="font-medium text-foreground">{t('seedPassphraseLabel')}</span>
          <Input
            type="password"
            autoComplete="off"
            autoFocus
            readOnly={busy}
            value={passphrase}
            onChange={(e) => {
              setPassphrase(e.target.value);
              setError(null);
              setNote(null);
            }}
            placeholder={t('seedPassphrasePlaceholder')}
            aria-invalid={errorText !== null}
            aria-describedby={errorText !== null ? 'seed-access-error' : undefined}
            data-testid="seed-access-passphrase"
          />
        </label>
      ) : null}

      {errorText !== null ? (
        <p id="seed-access-error" role="alert" className="text-sm text-destructive-text">
          {errorText}
        </p>
      ) : null}
      {noteText !== null ? (
        <p role="status" className="text-sm text-muted-foreground" data-testid="seed-access-note">
          {noteText}
        </p>
      ) : null}

      <DialogFooter className="flex-col gap-2 sm:flex-row">
        <Button
          type="button"
          variant="outline"
          disabled={busy || !ready}
          onClick={() => void exportFile()}
          data-testid="seed-access-export"
        >
          <KeyRound aria-hidden="true" />
          <span>{t('seedExportAction')}</span>
        </Button>
        <Button type="submit" disabled={busy || !ready} data-testid="seed-access-reveal">
          <Eye aria-hidden="true" />
          <span>{t('seedRevealAction')}</span>
        </Button>
      </DialogFooter>

      {/* A keyboard-reachable cancel is provided by the dialog's close affordance;
          a redundant button is omitted to keep the footer to the two actions. Kept
          a native sr-only <button> (not the Button primitive) — the primitive's
          sizing would fight the sr-only utility on an intentionally hidden control. */}
      <button type="button" className="sr-only" onClick={onClose}>
        {tVault('dialogClose')}
      </button>
    </form>
  );
}

// The transient reveal view: the seed is masked behind a press-and-hold control so
// it is not exposed the instant the dialog opens, with a copy affordance. Closing
// the dialog drops the seed from state.
function RevealedSeed({
  seed,
  onClose,
}: {
  readonly seed: string;
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('identity');
  const [held, setHeld] = useState(false);
  const { isCopied, copy, shown } = useCopySeed<HTMLButtonElement>(seed);

  return (
    <div className="flex flex-col gap-4" data-testid="seed-revealed">
      <DialogHeader>
        <DialogTitle>{t('seedRevealedTitle')}</DialogTitle>
        <DialogDescription>{t('seedRevealedBody')}</DialogDescription>
      </DialogHeader>

      <div className="flex items-stretch gap-2">
        <button
          // Only while it is on the screen: a copy of the text around it has no seed in it.
          ref={held ? shown : null}
          type="button"
          // Press-and-hold to reveal: shown masked by default, revealed only while
          // the pointer/key is held down, so the seed is never on screen by accident.
          // Kept a native <button> (not the Button primitive): a left-aligned
          // monospace reveal box, not a standard centered action button.
          onPointerDown={() => setHeld(true)}
          onPointerUp={() => setHeld(false)}
          onPointerLeave={() => setHeld(false)}
          onKeyDown={(e) => {
            if (e.key === ' ' || e.key === 'Enter') setHeld(true);
          }}
          onKeyUp={() => setHeld(false)}
          onBlur={() => setHeld(false)}
          aria-label={t('seedHoldToReveal')}
          data-testid="seed-hold-to-reveal"
          data-revealed={held ? 'true' : 'false'}
          className="flex-1 select-none break-all rounded-md border border-input bg-muted px-3 py-2 text-left font-mono text-xs text-foreground focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          {held ? seed : t('seedHoldToReveal')}
        </button>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          onClick={copy}
          aria-label={isCopied ? t('seedCopied') : t('seedCopy')}
          data-testid="seed-copy"
        >
          {isCopied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
        </Button>
      </div>

      <DialogFooter>
        <Button type="button" onClick={onClose} data-testid="seed-revealed-done">
          {t('seedDone')}
        </Button>
      </DialogFooter>
    </div>
  );
}
