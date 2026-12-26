// What can be done with the identities: a new one, one from its seed, another name, the
// archive, and the seed itself.
//
// All of it needs an open vault, so who shows any of it keeps it in `UntilLock`. The core
// asks the user itself before it does what cannot be taken back. A seed is here only while
// its dialog is open: in the one that makes an identity, for it to be backed up, in the one
// that imports, where it is typed, and in the one that reveals it.

import { Archive, ArchiveRestore, Eye, FilePlus2, KeyRound, Pencil, Plus } from 'lucide-react';
import { type FormEvent, type ReactElement, useCallback, useEffect, useRef, useState } from 'react';
import { useTranslations } from 'use-intl';

import type { Action } from './actions';
import { commands } from '../bindings';
import type { IdentityProjection } from '../bindings';
import { useCopiesOf } from '../hooks/use-copy-seed';
import type { CommandResult } from '../lib/ipc';
import { isOk, settled } from '../lib/ipc';
import { vaultErrorKey, type VaultErrorKey } from '../lib/vault-errors';
import { useToastStore } from '../stores/toast-store';
import { GenerateIdentityDialog } from './generate-identity-dialog';
import { SeedAccessDialog } from './seed-access-dialog';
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
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from './ui/dropdown-menu';
import { Input } from './ui/input';
import { Textarea } from './ui/textarea';

export interface IdentityActionsProps {
  // Called when the identities are other ones than before, or are called something else.
  readonly onChanged: () => void;
}

// The two ways to another identity, as actions, and the dialogs they open.
function useNewIdentity(onChanged: () => void): {
  readonly actions: readonly Action[];
  readonly dialogs: ReactElement;
} {
  const t = useTranslations('identity');
  const [isGenerating, setIsGenerating] = useState(false);
  const [isImporting, setIsImporting] = useState(false);
  return {
    actions: [
      {
        id: 'generate',
        label: t('generate'),
        icon: KeyRound,
        run: () => setIsGenerating(true),
      },
      { id: 'import', label: t('import'), icon: FilePlus2, run: () => setIsImporting(true) },
    ],
    dialogs: (
      <>
        <GenerateIdentityDialog
          open={isGenerating}
          onOpenChange={setIsGenerating}
          onChanged={onChanged}
        />
        <ImportDialog open={isImporting} onOpenChange={setIsImporting} onChanged={onChanged} />
      </>
    ),
  };
}

// They as buttons, for where there is no identity yet.
export function IdentityActions({ onChanged }: IdentityActionsProps): ReactElement {
  const { actions, dialogs } = useNewIdentity(onChanged);
  return (
    <div className="flex flex-wrap gap-2" data-testid="identity-actions">
      {actions.map(({ id, label, icon: Icon, run }, index) => (
        <Button
          key={id}
          variant={index === 0 ? 'default' : 'outline'}
          size="sm"
          onClick={run}
          data-testid={`identity-${id}`}
        >
          <Icon aria-hidden="true" />
          {label}
        </Button>
      ))}
      {dialogs}
    </div>
  );
}

// They as a menu behind a plus, for a bar.
export function NewIdentityMenu({ onChanged }: IdentityActionsProps): ReactElement {
  const t = useTranslations('identity');
  const { actions, dialogs } = useNewIdentity(onChanged);
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t('add')}
            title={t('add')}
            data-testid="identity-add"
          >
            <Plus aria-hidden="true" />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          {actions.map(({ id, label, icon: Icon, run }) => (
            <DropdownMenuItem key={id} onSelect={run} data-testid={`identity-${id}`}>
              <Icon aria-hidden="true" />
              {label}
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
      {dialogs}
    </>
  );
}

// A small dialog that collects a (non-secret) label and runs a command returning
// a projection. Used by rename (seeded with the current label). Generate has its
// own seed-first ceremony (GenerateIdentityDialog). The label is plaintext
// metadata, not a secret.
function LabelPromptDialog({
  open,
  onOpenChange,
  title,
  submitLabel,
  onSubmit,
  onChanged,
  initialLabel = '',
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: string;
  readonly submitLabel: string;
  readonly onSubmit: (label: string) => Promise<CommandResult<IdentityProjection>>;
  readonly onChanged: () => void;
  // The value the input is seeded with each time the dialog opens. Rename passes
  // the current label so the user edits in place.
  readonly initialLabel?: string;
}): ReactElement {
  const t = useTranslations('identity');
  const tVault = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const [label, setLabel] = useState(initialLabel);
  // Failure/decline are held as tokens, never translated strings, so a locale swap
  // re-renders the message correctly.
  const [failure, setFailure] = useState<VaultErrorKey | null>(null);
  // Neutral acknowledgement when the user declined the native confirm — their
  // own cancel, never presented as an app failure.
  const [declined, setDeclined] = useState(false);
  const [busy, setBusy] = useState(false);

  // Seed the input from `initialLabel` (rename shows the current label to edit in
  // place) and clear any error whenever the dialog opens or closes. Re-seeding on
  // close means stale input never persists across opens.
  useEffect(() => {
    setLabel(initialLabel);
    setFailure(null);
    setDeclined(false);
  }, [open, initialLabel]);

  const submit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (busy || label.trim().length === 0) return;
      setBusy(true);
      setFailure(null);
      setDeclined(false);
      const result = await settled(onSubmit(label.trim()));
      if (isOk(result)) {
        setLabel('');
        onChanged();
        onOpenChange(false);
      } else if (result.error.code === 'confirmation-denied') {
        setDeclined(true);
      } else {
        setFailure(vaultErrorKey(result.error.code));
      }
      setBusy(false);
    },
    [busy, label, onSubmit, onChanged, onOpenChange],
  );

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={tVault('dialogClose')}>
        <form onSubmit={submit} className="flex flex-col gap-4" data-testid="identity-label-form">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
          </DialogHeader>
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="font-medium text-foreground">{t('fieldLabel')}</span>
            <Input
              type="text"
              autoFocus
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              data-testid="identity-label-input"
            />
          </label>
          {failure !== null ? (
            <p role="alert" className="text-sm text-destructive-text">
              {tVault(failure)}
            </p>
          ) : null}
          {declined ? (
            <p
              role="status"
              className="text-sm text-muted-foreground"
              data-testid="identity-label-note"
            >
              {tConfirm('declined')}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="submit" disabled={busy || label.trim().length === 0}>
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

const copyNothing = (): void => {};

// Import collects a label and the seed text. The seed text is a SecretInput on
// the wire — typed as a plain string in the bindings — held only in this local
// state and cleared on submit/close. It is parsed in-core and never returned.
function ImportDialog({
  open,
  onOpenChange,
  onChanged,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly onChanged: () => void;
}): ReactElement {
  const t = useTranslations('identity');
  const tVault = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const [label, setLabel] = useState('');
  const [seedText, setSeedText] = useState('');
  // Error/decline held as semantic tokens, never translated strings, so a locale
  // swap re-renders correctly.
  const [error, setError] = useState<'seed-parse' | VaultErrorKey | null>(null);
  // Neutral acknowledgement of a declined native confirm. It matters doubly
  // here: the typed seed is wiped on every outcome, so an unexplained decline
  // would leave an emptied form that reads as a failed import.
  const [declined, setDeclined] = useState(false);
  const [busy, setBusy] = useState(false);

  const clearSecret = useCallback(() => setSeedText(''), []);

  // Whoever types a seed here has it already. A copy made by the page would be in the history of
  // the clipboard and on the other devices of the user, so there is none.
  const seedField = useRef<HTMLTextAreaElement>(null);
  useCopiesOf(seedField, copyNothing);

  // Wipe the local seed copy (and the label/error) whenever the dialog closes —
  // a dismissed import must never leave the typed seed sitting in component state.
  useEffect(() => {
    if (!open) {
      setSeedText('');
      setLabel('');
      setError(null);
      setDeclined(false);
    }
  }, [open]);

  const submit = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (busy || label.trim().length === 0 || seedText.trim().length === 0) return;
      setBusy(true);
      setError(null);
      setDeclined(false);
      const importing = settled(commands.importIdentity(label.trim(), seedText.trim()));
      // The seed is with the core now, and is not kept here whatever becomes of it.
      clearSecret();
      const result = await importing;
      if (isOk(result)) {
        setLabel('');
        onChanged();
        onOpenChange(false);
      } else if (result.error.code === 'confirmation-denied') {
        setDeclined(true);
      } else {
        setError(
          result.error.code === 'seed-parse' ? 'seed-parse' : vaultErrorKey(result.error.code),
        );
      }
      setBusy(false);
    },
    [busy, label, seedText, clearSecret, onChanged, onOpenChange],
  );

  const errorText =
    error === null ? null : error === 'seed-parse' ? t('seedParseError') : tVault(error);

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={tVault('dialogClose')}>
        <form onSubmit={submit} className="flex flex-col gap-4" data-testid="identity-import-form">
          <DialogHeader>
            <DialogTitle>{t('import')}</DialogTitle>
            <DialogDescription>
              {t.rich('importDescription', {
                code: (chunks) => <code>{chunks}</code>,
              })}
            </DialogDescription>
          </DialogHeader>
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="font-medium text-foreground">{t('fieldLabel')}</span>
            <Input
              type="text"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              data-testid="identity-import-label-input"
            />
          </label>
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="font-medium text-foreground">{t('fieldSeed')}</span>
            <Textarea
              ref={seedField}
              autoComplete="off"
              spellCheck={false}
              rows={2}
              readOnly={busy}
              value={seedText}
              onChange={(e) => setSeedText(e.target.value)}
              data-testid="identity-import-seed-input"
              className="resize-none font-mono text-xs"
            />
          </label>
          {errorText !== null ? (
            <p role="alert" className="text-sm text-destructive-text">
              {errorText}
            </p>
          ) : null}
          {declined ? (
            <p
              role="status"
              className="text-sm text-muted-foreground"
              data-testid="identity-import-note"
            >
              {tConfirm('declined')}
            </p>
          ) : null}
          <DialogFooter>
            <Button
              type="submit"
              disabled={busy || label.trim().length === 0 || seedText.trim().length === 0}
            >
              {t('import')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

// What can be done with one identity, and the dialogs that this opens.
export function useIdentityActions(onChanged: () => void): {
  readonly actionsOf: (identity: IdentityProjection, name: string) => readonly Action[];
  readonly dialogs: ReactElement;
} {
  const t = useTranslations('identity');
  const tVault = useTranslations('vault');
  const say = useToastStore((s) => s.say);
  const [renamed, setRenamed] = useState<{ readonly id: string; readonly name: string } | null>(
    null,
  );
  const [revealed, setRevealed] = useState<string | null>(null);

  const setArchived = async (identity: IdentityProjection, isArchived: boolean): Promise<void> => {
    const result = await settled(commands.archiveIdentity(identity.identity_id, isArchived));
    if (isOk(result)) onChanged();
    // The user has said no to the question of the core, and knows it.
    else if (result.error.code !== 'confirmation-denied') {
      say({ tone: 'problem', text: tVault(vaultErrorKey(result.error.code)) });
    }
  };

  return {
    actionsOf: (identity, name) => [
      {
        id: 'rename',
        label: t('rename'),
        icon: Pencil,
        run: () => setRenamed({ id: identity.identity_id, name }),
      },
      {
        id: 'seed',
        label: t('revealSeed'),
        icon: Eye,
        run: () => setRevealed(identity.identity_id),
      },
      {
        id: 'archive',
        label: identity.archived ? t('unarchive') : t('archive'),
        icon: identity.archived ? ArchiveRestore : Archive,
        startsGroup: true,
        run: () => void setArchived(identity, !identity.archived),
      },
    ],
    dialogs: (
      <>
        {renamed === null ? null : (
          <LabelPromptDialog
            open
            onOpenChange={(isOpen) => {
              if (!isOpen) setRenamed(null);
            }}
            title={t('rename')}
            submitLabel={t('rename')}
            initialLabel={renamed.name}
            onSubmit={(label) => commands.renameIdentity(renamed.id, label)}
            onChanged={onChanged}
          />
        )}
        {revealed === null ? null : (
          <SeedAccessDialog
            identityId={revealed}
            open
            onOpenChange={(isOpen) => {
              if (!isOpen) setRevealed(null);
            }}
          />
        )}
      </>
    ),
  };
}
