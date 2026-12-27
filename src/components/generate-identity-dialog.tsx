// The seed-first generate-identity ceremony — preview / regenerate / back up /
// commit — mirroring the web's IdentitySeedCeremony.
//
// FLOW
//   1. On open, `preview_candidate_identity` mints a candidate seed IN THE CORE
//      and returns only its public projection + an opaque token. The PREVIEW phase
//      renders the candidate's avatar + fingerprint. Regenerate just previews
//      again (a new candidate token + projection); the prior candidate is dropped
//      core-side on its sweep/cap. Continue moves to the backup phase.
//   2. The SAVE phase reveals the candidate seed (the ONE deliberate
//      seed-to-webview path here) for backup, collects an optional label, and
//      requires the user to copy or download the seed and tick "I saved it" before
//      committing. Save calls `commit_candidate_identity`, which inserts the seed
//      and re-wraps the vault (its own native confirm fires core-side).
//
// SECRET BOUNDARY — the candidate seed. It is allowed in the webview ONLY here
// and ONLY at the backup step, because the user is creating their own brand-new
// identity and must back up its seed before it is committed (exactly as the web
// shows a freshly generated seed during creation). It is held SOLELY in this
// component's local state, never written to a store / prop / persisted state, and
// cleared on commit, cancel, and dialog close. The core is told of every candidate
// that is not to become an identity, so that it forgets the seed at once: one that was
// replaced, one that is on the screen when the dialog closes, and one that comes only
// after that.

import { Check, Copy, Download, KeyRound, RefreshCw } from 'lucide-react';
import { type ReactElement, useCallback, useEffect, useRef, useState } from 'react';
import { useTranslations } from 'use-intl';

import { useCopySeed } from '../hooks/use-copy-seed';
import { commands } from '../bindings';
import type { CandidateProjection } from '../bindings';
import { isOk, settled } from '../lib/ipc';
import { vaultErrorKey, type VaultErrorKey } from '../lib/vault-errors';
import { Fingerprint } from './fingerprint';
import { Button } from './ui/button';
import { Checkbox } from './ui/checkbox';
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from './ui/dialog';
import { Input } from './ui/input';
const FINGERPRINT_SHORT_CHARS = 16;

export interface GenerateIdentityDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  // Called after the identity is committed so the parent re-fetches the projection
  // + labeled list (the same `onChanged` the other identity mutations use).
  readonly onChanged: () => void;
}

// The dialog body is keyed on `open` (remounted each open) so the candidate token,
// the revealed seed, the label, and every transient flag start fresh and are
// dropped on close — the candidate seed never survives a dialog dismissal.
export function GenerateIdentityDialog({
  open,
  onOpenChange,
  onChanged,
}: GenerateIdentityDialogProps): ReactElement {
  const tVault = useTranslations('vault');
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={tVault('dialogClose')} data-testid="generate-identity-dialog">
        {open ? <GenerateBody onChanged={onChanged} onClose={() => onOpenChange(false)} /> : null}
      </DialogContent>
    </Dialog>
  );
}

interface Candidate {
  readonly token: string;
  readonly projection: CandidateProjection;
}

// Each phase carries the candidate it is about. The seed the user backs up and the
// token that is committed must belong to one candidate: a mix-up would create an
// identity whose backup opens another one.
type Phase =
  // The first preview is still in flight.
  | { kind: 'loading' }
  // Showing the candidate; Regenerate replaces it.
  | { kind: 'preview'; candidate: Candidate }
  // The seed has been revealed for backup.
  | { kind: 'save'; candidate: Candidate; seed: string }
  // The candidate expired/was revoked mid-ceremony; offer to restart.
  | { kind: 'expired' };

function candidateOf(phase: Phase): Candidate | null {
  return 'candidate' in phase ? phase.candidate : null;
}

function discard(token: string): void {
  void settled(commands.discardCandidateIdentity(token));
}

function GenerateBody({
  onChanged,
  onClose,
}: {
  readonly onChanged: () => void;
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('identity');
  const [phase, setPhase] = useState<Phase>({ kind: 'loading' });
  const [busy, setBusy] = useState(false);
  // Counts the requests to the core. Only the latest one decides the phase; the
  // answer to a superseded one is dropped.
  const lastRequest = useRef(0);
  // The last save that was asked for. It goes on when the dialog closes.
  const save = useRef<Promise<unknown> | null>(null);

  const advance = useCallback(async (request: () => Promise<Phase>): Promise<void> => {
    lastRequest.current += 1;
    const thisRequest = lastRequest.current;
    setBusy(true);
    const next = await request();
    if (thisRequest !== lastRequest.current) {
      const nobodys = candidateOf(next);
      if (nobodys !== null) discard(nobodys.token);
      return;
    }
    setBusy(false);
    setPhase(next);
  }, []);

  // Mint a candidate. A failure (e.g. the vault locked) routes to the expired state
  // so the user can restart with a fresh preview.
  const preview = useCallback(
    () =>
      advance(async () => {
        const result = await settled(commands.previewCandidateIdentity());
        if (!isOk(result)) return { kind: 'expired' };
        const { candidate_token: token, projection } = result.data;
        return { kind: 'preview', candidate: { token, projection } };
      }),
    [advance],
  );

  useEffect(() => {
    void preview();
    return () => {
      lastRequest.current += 1;
    };
  }, [preview]);

  const token = candidateOf(phase)?.token ?? null;
  useEffect(() => {
    if (token === null) return;
    return () => {
      // A candidate that is being saved is needed until that has ended. Without it nothing
      // would be saved, and the user would have the backup of an identity that is not there.
      if (save.current === null) discard(token);
      else void save.current.then(() => discard(token));
    };
  }, [token]);

  if (phase.kind === 'expired') {
    return <Expired onRestart={() => void preview()} />;
  }

  if (phase.kind === 'loading') {
    // A minimal, secret-free shell.
    return (
      <div className="flex flex-col gap-4" data-testid="generate-loading">
        <DialogHeader>
          <DialogTitle>{t('genTitle')}</DialogTitle>
        </DialogHeader>
      </div>
    );
  }

  const { candidate } = phase;

  if (phase.kind === 'save') {
    return (
      <SavePhase
        token={candidate.token}
        seed={phase.seed}
        onSaving={(asked) => (save.current = asked)}
        onChanged={onChanged}
        onClose={onClose}
        onExpired={() => setPhase({ kind: 'expired' })}
      />
    );
  }

  // Preview phase. Continue reveals the candidate seed for the backup step; a
  // failed reveal (revoked/expired candidate) routes to the restart state.
  const onContinue = (): Promise<void> =>
    advance(async () => {
      const result = await settled(commands.revealCandidateSeed(candidate.token));
      return isOk(result)
        ? { kind: 'save', candidate, seed: result.data.seed }
        : { kind: 'expired' };
    });

  return (
    <div className="flex flex-col gap-4" data-testid="generate-preview">
      <DialogHeader>
        <DialogTitle>{t('genTitle')}</DialogTitle>
        <DialogDescription>{t('genPreviewBody')}</DialogDescription>
      </DialogHeader>

      <div className="flex items-center gap-4">
        <Fingerprint
          value={candidate.projection.fingerprint}
          size={64}
          ariaLabel={t('genFingerprintLabel')}
        />
        <div className="flex min-w-0 flex-col gap-1">
          <span className="text-sm font-medium text-foreground">{t('genFingerprintLabel')}</span>
          <code
            className="break-all font-mono text-xs text-muted-foreground"
            data-testid="generate-fingerprint"
          >
            {candidate.projection.fingerprint.slice(0, FINGERPRINT_SHORT_CHARS)}
          </code>
        </div>
      </div>

      <div className="flex flex-col gap-2 sm:flex-row">
        <Button
          type="button"
          variant="outline"
          disabled={busy}
          onClick={() => void preview()}
          data-testid="generate-regenerate"
        >
          <RefreshCw aria-hidden="true" />
          <span>{t('genRegenerate')}</span>
        </Button>
        <Button
          type="button"
          disabled={busy}
          onClick={() => void onContinue()}
          data-testid="generate-continue"
        >
          <span>{t('genContinue')}</span>
        </Button>
      </div>
    </div>
  );
}

// The backup + commit step. The seed is held only in this subtree's props (lifted
// from GenerateBody's local state, which is cleared on close); it is copied /
// written to a local file, then dropped once committed.
function SavePhase({
  token,
  seed,
  onSaving,
  onChanged,
  onClose,
  onExpired,
}: {
  readonly token: string;
  readonly seed: string;
  readonly onSaving: (save: Promise<unknown>) => void;
  readonly onChanged: () => void;
  readonly onClose: () => void;
  readonly onExpired: () => void;
}): ReactElement {
  const t = useTranslations('identity');
  const tConfirm = useTranslations('confirm');
  const tVault = useTranslations('vault');
  const [label, setLabel] = useState('');
  const { isCopied, copy, shown } = useCopySeed<HTMLElement>(seed);
  // The name of the file the seed is in, once it was written.
  const [savedTo, setSavedTo] = useState<string | null>(null);
  const [exportFailed, setExportFailed] = useState(false);
  const [savedConfirmed, setSavedConfirmed] = useState(false);
  const [busy, setBusy] = useState(false);
  // Neutral acknowledgement when the user declined the native confirm — the
  // candidate is still alive and Create can be pressed again.
  const [declined, setDeclined] = useState(false);
  const [failure, setFailure] = useState<VaultErrorKey | null>(null);

  const onExport = useCallback(async (): Promise<void> => {
    setSavedTo(null);
    setExportFailed(false);
    const result = await settled(commands.exportCandidateSeedToFile(token, label.trim()));
    if (isOk(result)) {
      // Whoever closed the choice of a file knows that nothing was written.
      if (result.data.written) setSavedTo(result.data.path_basename);
    } else if (result.error.code === 'no-vault') {
      onExpired();
    } else {
      setExportFailed(true);
    }
  }, [token, label, onExpired]);

  const onSave = useCallback(async (): Promise<void> => {
    if (busy || !savedConfirmed) return;
    setBusy(true);
    setDeclined(false);
    setFailure(null);
    const save = settled(commands.commitCandidateIdentity(token, label.trim()));
    onSaving(save);
    const result = await save;
    if (isOk(result)) {
      onChanged();
      onClose();
    } else if (result.error.code === 'no-vault') {
      // The candidate was revoked/expired (e.g. the vault locked mid-ceremony):
      // restart with a fresh preview.
      onExpired();
    } else if (result.error.code === 'confirmation-denied') {
      // The user declined the native confirm. The candidate is still alive, so
      // Create can be pressed again — but the decline must be acknowledged, or
      // the closed OS dialog with no reaction reads as a hang.
      setDeclined(true);
    } else {
      setFailure(vaultErrorKey(result.error.code));
    }
    setBusy(false);
  }, [busy, savedConfirmed, token, label, onSaving, onChanged, onClose, onExpired]);

  return (
    <div className="flex flex-col gap-4" data-testid="generate-save">
      <DialogHeader>
        <DialogTitle>{t('genSaveTitle')}</DialogTitle>
        <DialogDescription>{t('genSaveBody')}</DialogDescription>
      </DialogHeader>

      <label className="flex flex-col gap-1.5 text-sm">
        <span className="font-medium text-foreground">{t('genLabelLabel')}</span>
        <Input
          type="text"
          value={label}
          maxLength={64}
          onChange={(e) => setLabel(e.target.value)}
          placeholder={t('genLabelPlaceholder')}
          data-testid="generate-label-input"
        />
      </label>

      {/* It cannot be selected: on Linux that alone puts it on a clipboard, unmarked. */}
      <code
        ref={shown}
        className="block max-h-24 select-none overflow-y-auto break-all rounded-md border border-input bg-muted px-3 py-2 font-mono text-xs text-foreground"
        data-testid="generate-seed"
      >
        {seed}
      </code>

      <div className="flex flex-col gap-2 sm:flex-row">
        <Button
          type="button"
          variant="outline"
          className="flex-1"
          onClick={copy}
          data-testid="generate-copy"
        >
          {isCopied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
          <span>{isCopied ? t('genCopied') : t('genCopySeed')}</span>
        </Button>
        <Button
          type="button"
          variant="outline"
          className="flex-1"
          onClick={() => void onExport()}
          data-testid="generate-export"
        >
          {savedTo === null ? <Download aria-hidden="true" /> : <Check aria-hidden="true" />}
          <span>{t('seedExportAction')}</span>
        </Button>
      </div>
      {savedTo === null ? null : (
        <p role="status" data-testid="generate-exported" className="text-sm text-muted-foreground">
          {t('seedExported', { basename: savedTo })}
        </p>
      )}
      {exportFailed ? (
        <p
          role="alert"
          data-testid="generate-export-failed"
          className="text-sm text-destructive-text"
        >
          {tVault('genericError')}
        </p>
      ) : null}

      <label className="flex items-start gap-3 text-sm">
        <Checkbox
          checked={savedConfirmed}
          onCheckedChange={(v) => setSavedConfirmed(v === true)}
          data-testid="generate-saved-confirm"
        />
        <span className="leading-snug text-foreground">{t('genSavedConfirm')}</span>
      </label>

      {declined ? (
        <p
          role="status"
          data-testid="generate-confirm-declined"
          className="text-sm text-muted-foreground"
        >
          {tConfirm('declined')}
        </p>
      ) : null}
      {failure !== null ? (
        <p role="alert" className="text-sm text-destructive-text">
          {tVault(failure)}
        </p>
      ) : null}

      <Button
        type="button"
        disabled={busy || !savedConfirmed}
        onClick={() => void onSave()}
        data-testid="generate-save-submit"
      >
        <KeyRound aria-hidden="true" />
        <span>{t('genSave')}</span>
      </Button>
    </div>
  );
}

// The candidate expired/was revoked (the vault locked, or its TTL elapsed). Offer
// a single restart that mints a fresh candidate.
function Expired({ onRestart }: { readonly onRestart: () => void }): ReactElement {
  const t = useTranslations('identity');
  return (
    <div className="flex flex-col gap-4" data-testid="generate-expired">
      <DialogHeader>
        <DialogTitle>{t('genTitle')}</DialogTitle>
        <DialogDescription>{t('genExpired')}</DialogDescription>
      </DialogHeader>
      <Button type="button" onClick={onRestart} data-testid="generate-restart">
        <RefreshCw aria-hidden="true" />
        <span>{t('genRestart')}</span>
      </Button>
    </div>
  );
}
