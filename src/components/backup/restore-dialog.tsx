// The window in which a backup is opened, shows what is in it, and is taken over. How far
// that is, the store says (`stores/restore-store.ts`).

import { File } from 'lucide-react';
import {
  type FormEvent,
  type ReactElement,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { ContactConflicts } from './contact-conflicts';
import { gatewayNames, useAdded } from './use-added';
import { useChooseBackup } from './use-choose-backup';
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
import { PassphraseField, useFormError } from '../vault-fields';
import type { ArchiveTakenDto, IpcErrorCode } from '../../bindings';
import { formatBlockTime } from '../../lib/block-time';
import { vaultErrorKey } from '../../lib/vault-errors';
import { useLockStore } from '../../stores/lock-store';
import { type Restoring, useRestoreStore } from '../../stores/restore-store';
import { askToUnlock } from '../../stores/unlock-store';

// Mounted once, beside the screens: what comes with a backup may well take away the button
// that began it.
export function RestoreDialog(): ReactElement {
  const tVault = useTranslations('vault');
  const restoring = useRestoreStore((s) => s.restoring);
  const close = useRestoreStore((s) => s.close);
  return (
    <Dialog
      open={restoring !== null}
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent
        closeLabel={tVault('dialogClose')}
        data-testid="backup-restore-dialog"
        className="max-w-lg"
      >
        {restoring === null ? null : <Step restoring={restoring} />}
      </DialogContent>
    </Dialog>
  );
}

function Step({ restoring }: { readonly restoring: Restoring }): ReactElement {
  switch (restoring.step) {
    case 'closed':
    case 'opening':
      return (
        <UntilLock>
          <OpenForm key={restoring.file.id} restoring={restoring} />
        </UntilLock>
      );
    case 'open':
    case 'taking':
      return <TakeOver key={restoring.id} restoring={restoring} />;
    case 'taken':
      return <Restored taken={restoring.taken} />;
  }
}

type At<S extends Restoring['step']> = Extract<Restoring, { readonly step: S }>;

const NOT_OPENED = {
  'wrong-passphrase': 'wrongPassphrase',
  'archive-damaged': 'damaged',
  'archive-newer-format': 'newerFormat',
  'file-unavailable': 'unreadable',
} as const satisfies Partial<Record<IpcErrorCode, string>>;

function OpenForm({
  restoring,
}: {
  readonly restoring: At<'closed'> | At<'opening'>;
}): ReactElement {
  const t = useTranslations('backup');
  const tVault = useTranslations('vault');
  const open = useRestoreStore((s) => s.open);
  const chooseOther = useChooseBackup();
  const [passphrase, setPassphrase] = useState('');
  const { file } = restoring;
  const isBusy = restoring.step === 'opening';
  const problem = isBusy ? null : restoring.problem;
  const reason = NOT_OPENED[problem as keyof typeof NOT_OPENED];
  const { errorId, errorLine } = useFormError(
    problem === null || problem === 'cancelled'
      ? null
      : reason === undefined
        ? tVault('genericError')
        : t(reason),
  );

  const submit = (event: FormEvent): void => {
    event.preventDefault();
    if (isBusy || passphrase.length === 0) return;
    void open(passphrase);
    setPassphrase('');
  };

  return (
    <form onSubmit={submit} className="flex flex-col gap-4" data-testid="backup-open-form">
      <DialogHeader>
        <DialogTitle>{t('openTitle')}</DialogTitle>
        <DialogDescription className="flex items-center gap-1.5" title={file.folder}>
          <File size={14} aria-hidden="true" className="shrink-0" />
          <span className="min-w-0 truncate">{file.name}</span>
        </DialogDescription>
      </DialogHeader>
      {problem === 'cancelled' ? (
        <p role="status" className="text-sm text-pretty text-foreground" data-testid="backup-gone">
          {t('closed')}
        </p>
      ) : null}
      <PassphraseField
        autoFocus
        isBusy={isBusy}
        label={t('passphraseLabel')}
        value={passphrase}
        onChange={setPassphrase}
        errorId={problem === 'wrong-passphrase' ? errorId : undefined}
        testId="backup-passphrase"
      />
      {errorLine}
      <DialogFooter>
        <Button
          type="button"
          variant="outline"
          onClick={chooseOther}
          disabled={isBusy}
          data-testid="backup-other-file"
        >
          {t('otherFile')}
        </Button>
        <Button
          type="submit"
          disabled={isBusy || passphrase.length === 0}
          data-testid="backup-open-submit"
        >
          {t('openSubmit')}
        </Button>
      </DialogFooter>
    </form>
  );
}

// The title of a step that comes in the place of a form. The focus was in that, and goes on
// from here, which says to a screen reader what has come.
function StepTitle({ children }: { readonly children: ReactNode }): ReactElement {
  const title = useRef<HTMLHeadingElement>(null);
  useEffect(() => title.current?.focus(), []);
  return (
    <DialogTitle ref={title} tabIndex={-1} className="outline-hidden">
      {children}
    </DialogTitle>
  );
}

function TakeOver({ restoring }: { readonly restoring: At<'open' | 'taking'> }): ReactElement {
  const t = useTranslations('backup');
  const tVault = useTranslations('vault');
  const tConfirm = useTranslations('confirm');
  const tChrome = useTranslations('chrome');
  const locale = useLocale();
  const added = useAdded();
  const take = useRestoreStore((s) => s.take);
  const isVaultOpen = useLockStore((s) => s.unlocked);
  const hasVault = useLockStore((s) => s.unlocked || s.vaultStatus?.exists === true);
  const { backup, problem, isPartlyIn } = restoring;
  const { identities, keys, data, conflicts } = backup;
  const isBusy = restoring.step === 'taking';
  // What the user wants, where there is something of it to come.
  const [wantsIdentities, setWantsIdentities] = useState(true);
  const [wantsKeys, setWantsKeys] = useState(true);
  const [replaced, setReplaced] = useState<ReadonlySet<string>>(new Set());
  const withIdentities = wantsIdentities && (identities?.new ?? 0) > 0;
  const withKeys = wantsKeys && (keys?.new ?? 0) > 0;
  const isDeclined = problem === 'confirmation-denied';
  const { errorLine } = useFormError(
    problem === null || isDeclined
      ? null
      : [
          problem === 'vault-full' ? t('vaultFull') : tVault(vaultErrorKey(problem)),
          isPartlyIn ? t('partlyIn') : '',
        ]
          .join(' ')
          .trim(),
  );

  const isVaultNeeded = (withIdentities || withKeys) && !isVaultOpen;
  const rest = added({ data });

  const submit = (): void => {
    if (isVaultNeeded) askToUnlock();
    else {
      const contacts = conflicts
        .map((one) => one.here.ed25519_pub)
        .filter((key) => replaced.has(key));
      void take({ identities: withIdentities, keys: withKeys, contacts });
    }
  };

  return (
    <div className="flex flex-col gap-4" data-testid="backup-preview">
      <DialogHeader>
        <StepTitle>{t('foundTitle')}</StepTitle>
        <DialogDescription>
          {t('savedOn', { date: formatBlockTime(backup.created_at, locale) })}
        </DialogDescription>
      </DialogHeader>

      {identities === null && keys === null ? null : (
        <div className="flex flex-col gap-3 rounded-lg border border-border bg-card p-3">
          {identities === null ? null : (
            <CheckRow
              label={t('identities')}
              hint={identities.new === 0 ? t('allHere') : t('newOf', identities)}
              checked={withIdentities}
              onChange={setWantsIdentities}
              isDisabled={isBusy || identities.new === 0}
              testId="backup-take-identities"
            />
          )}
          {keys === null ? null : (
            <CheckRow
              label={t('keys')}
              hint={
                keys.new + keys.others_here === 0
                  ? t('allHere')
                  : t('newOf', { new: keys.new, total: keys.total })
              }
              checked={withKeys}
              onChange={setWantsKeys}
              isDisabled={isBusy || keys.new === 0}
              testId="backup-take-keys"
            />
          )}
        </div>
      )}
      <div className="flex flex-col gap-1 text-sm text-pretty text-foreground">
        <p data-testid="backup-adds">
          {rest === null ? t('addsNothing') : t('adds', { list: rest })}
        </p>
        {(keys?.others_here ?? 0) === 0 ? null : (
          <p data-testid="backup-keys-kept">{t('keysKept', { n: keys?.others_here ?? 0 })}</p>
        )}
        {data.publications_ended === 0 ? null : <p data-testid="backup-ends">{t('endsHere')}</p>}
        {identities === null ? (
          <p className="text-muted-foreground">{t('withoutIdentities')}</p>
        ) : null}
      </div>
      <ContactConflicts
        conflicts={conflicts}
        replaced={replaced}
        onChange={setReplaced}
        disabled={isBusy}
      />
      {isVaultNeeded ? (
        <p className="text-sm text-pretty text-muted-foreground" data-testid="backup-vault-needed">
          {t('vaultNeeded')}
        </p>
      ) : null}
      {errorLine}
      {isDeclined ? (
        <p role="status" className="text-sm text-muted-foreground">
          {tConfirm('declined')}
        </p>
      ) : null}

      <DialogFooter>
        <Button onClick={submit} disabled={isBusy} data-testid="backup-take-over">
          {!isVaultNeeded
            ? t('restoreSubmit')
            : hasVault
              ? tChrome('unlockAction')
              : tVault('createSubmit')}
        </Button>
      </DialogFooter>
    </div>
  );
}

function Restored({ taken }: { readonly taken: ArchiveTakenDto }): ReactElement {
  const t = useTranslations('backup');
  const locale = useLocale();
  const close = useRestoreStore((s) => s.close);
  const list = useAdded()(taken);
  const outcome = useId();
  const { publications, drafts, drafts_in_both } = taken.data;
  const { without_key } = taken;
  return (
    <div className="flex flex-col gap-4" data-testid="backup-restored">
      <DialogHeader>
        <DialogTitle>{t('doneTitle')}</DialogTitle>
      </DialogHeader>
      <div id={outcome} className="flex flex-col gap-4 text-sm text-pretty text-foreground">
        <p data-testid="backup-added">
          {list === null ? t('doneNothing') : t('doneAdded', { list })}
        </p>
        {drafts_in_both === 0 ? null : <p>{t('doneDrafts', { n: drafts_in_both })}</p>}
        {drafts + drafts_in_both === 0 ? null : <p>{t('doneDraftFiles')}</p>}
        {publications === 0 ? null : (
          <Notice testId="backup-publications">{t('donePublications')}</Notice>
        )}
        {without_key.length === 0 ? null : (
          <Notice testId="backup-without-key">
            {t('doneWithoutKey', {
              n: without_key.length,
              names: gatewayNames(without_key, locale),
            })}
          </Notice>
        )}
      </div>
      <DialogFooter>
        {/* The focus comes here, and all that came of it is said with the button. */}
        <Button onClick={close} autoFocus aria-describedby={outcome} data-testid="backup-done">
          {t('done')}
        </Button>
      </DialogFooter>
    </div>
  );
}
