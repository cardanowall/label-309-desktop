// A publication that is not finished, wherever it is shown: how far it is while it runs,
// what the app is asking the gateway about, or what stopped it and what the user can do.

import { useState, type FormEvent, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { PublicationDto_Serialize, PublicationOverviewDto } from '../bindings';
import { useIdentities } from '../hooks/use-identities';
import { useIdentityLabels } from '../hooks/use-identity-labels';
import { formatUsdBreakdownMicros } from '../lib/money';
import { isPutInOrderInSettings, publicationProblem } from '../lib/publication-problems';
import { selectSensitiveDisabled, useLockStore } from '../stores/lock-store';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { askToUnlock } from '../stores/unlock-store';
import { RowState, type StateTone } from './row-state';
import { Button } from './ui/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { Notice } from './ui/notice';
import { Progress } from './ui/progress';
import { NOTHING_TYPED, PassphraseField } from './vault-fields';

const STATES = {
  running: { tone: 'waiting', label: 'stateRunning' },
  asking: { tone: 'waiting', label: 'stateAsking' },
  stopped: { tone: 'unknown', label: 'stateStopped' },
} as const satisfies Record<
  PublicationDto_Serialize['state'],
  { readonly tone: StateTone; readonly label: string }
>;

export function PublicationState({
  publication: { state },
}: {
  readonly publication: PublicationDto_Serialize;
}): ReactElement {
  const t = useTranslations('publication');
  const { tone, label } = STATES[state];
  return (
    <RowState tone={tone} state={state}>
      {t(label)}
    </RowState>
  );
}

// What records are called that are not published yet: by their files, or as the
// list of hashes they are.
export function useContentTitle(): (files: readonly string[], leaves: number) => string {
  const t = useTranslations('publication');
  return ([name, ...others], leaves) =>
    name === undefined
      ? t('titleMerkle', { leaves })
      : t('titleFiles', { name, more: others.length });
}

export function usePublicationTitle(): (overview: PublicationOverviewDto | null) => string {
  const t = useTranslations('publication');
  const titleOf = useContentTitle();
  return (overview) =>
    overview === null ? t('titleDamaged') : titleOf(overview.files, Number(overview.leaf_count));
}

// The percent of the bytes, or null when there is no telling.
function percentOf(done: string, total: string): number | null {
  const all = Number(total);
  return all > 0 ? (Number(done) / all) * 100 : null;
}

// How much of what was paid for storing files is known.
function paidOf(overview: PublicationOverviewDto | null): {
  readonly paid: string;
  readonly known: 'all' | 'some' | 'none' | 'nothing';
} {
  if (overview === null) return { paid: '0', known: 'none' };
  const { paid_usd_micros: paid, may_have_paid_more: isMore } = overview;
  if (paid === '0') return { paid, known: isMore ? 'none' : 'nothing' };
  return { paid, known: isMore ? 'some' : 'all' };
}

// How far a running publication is, with the way to stop it.
export function PublicationProgress({ id }: { readonly id: string }): ReactElement {
  const t = useTranslations('publication');
  const progress = usePublicationsStore((s) => s.progress[id]);
  const goesOn = usePublicationsStore((s) => s.goingOn[id] ?? false);
  const cancel = usePublicationsStore((s) => s.cancel);
  // Until the core has it there is nothing it could cancel.
  const isRunning = usePublicationsStore((s) =>
    s.unfinished.some((one) => one.id === id && one.state === 'running'),
  );
  const [isCancelling, setIsCancelling] = useState(false);

  const step =
    progress === undefined
      ? t('starting')
      : t('stage', {
          stage: progress.stage,
          single: progress.files === 1 ? 'yes' : 'no',
          file: progress.file + 1,
          files: progress.files,
        });

  return (
    <div className="flex flex-col gap-2" data-testid="publication-progress">
      <p className="flex flex-wrap justify-between gap-x-3 text-sm text-foreground">
        <span data-testid="publication-stage" data-stage={progress?.stage ?? 'starting'}>
          {step}
        </span>
        {progress !== undefined && progress.records > 1 ? (
          <span className="text-muted-foreground">
            {t('recordOf', { record: progress.record + 1, records: progress.records })}
          </span>
        ) : null}
      </p>
      <div className="flex items-center gap-3">
        <Progress
          value={
            progress === undefined ? null : percentOf(progress.done_bytes, progress.total_bytes)
          }
          aria-label={step}
          className="flex-1"
        />
        <Button
          variant="outline"
          size="sm"
          disabled={isCancelling || !isRunning}
          onClick={() => {
            setIsCancelling(true);
            void cancel(id).then(() => setIsCancelling(false));
          }}
          data-testid="publication-cancel"
        >
          {t('cancel')}
        </Button>
      </div>
      {progress?.waiting === true ? (
        <p
          role="status"
          className="text-sm text-muted-foreground"
          data-testid="publication-waiting"
        >
          {t('waiting')}
        </p>
      ) : null}
      {goesOn ? (
        <p role="status" className="text-sm text-foreground" data-testid="publication-goes-on">
          {t('cancelDeclined')}
        </p>
      ) : null}
    </div>
  );
}

// Why it does not go on when nothing has to be put in order first.
const STOPPED_BY: Record<PublicationDto_Serialize['wish'], string> = {
  publish: 'interrupted',
  cancel: 'cancelled',
  unknown: 'restored',
};

function GiveUpDialog({
  publication,
  isOpen,
  onOpenChange,
}: {
  readonly publication: PublicationDto_Serialize;
  readonly isOpen: boolean;
  readonly onOpenChange: (isOpen: boolean) => void;
}): ReactElement {
  const t = useTranslations('publication');
  const locale = useLocale();
  const giveUp = usePublicationsStore((s) => s.giveUp);
  const { overview } = publication;
  const { paid, known } = paidOf(overview);
  // What is lost, as far as is known, and what is not.
  const losses = [
    known === 'nothing'
      ? null
      : t('giveUpPaid', { known, paid: formatUsdBreakdownMicros(paid, locale) }),
    overview === null || overview.is_unanswered ? t('giveUpUnanswered') : null,
    overview !== null && overview.records_done > 0
      ? t('giveUpDone', { n: overview.records_done })
      : null,
  ].filter((line) => line !== null);

  return (
    <Dialog open={isOpen} onOpenChange={onOpenChange}>
      <DialogContent closeLabel={t('keep')} data-testid="publication-give-up-dialog">
        <DialogHeader>
          <DialogTitle>{t('giveUpTitle')}</DialogTitle>
          <DialogDescription asChild>
            <div className="flex flex-col gap-2">
              {(losses.length > 0 ? losses : [t('giveUpNothing')]).map((line) => (
                <p key={line}>{line}</p>
              ))}
            </div>
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <DialogClose asChild>
            <Button variant="outline" size="md">
              {t('keep')}
            </Button>
          </DialogClose>
          <Button
            variant="destructive"
            size="md"
            onClick={() => {
              onOpenChange(false);
              void giveUp(publication.id);
            }}
            data-testid="publication-give-up-confirm"
          >
            {t('giveUp')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

// The way to say where files of a publication are now.
function ChooseFiles({
  id,
  missing,
}: {
  readonly id: string;
  // The names of those that it cannot go on without.
  readonly missing: readonly string[];
}): ReactElement {
  const t = useTranslations('publication');
  const tCompose = useTranslations('compose');
  const placeFiles = usePublicationsStore((s) => s.placeFiles);
  const [state, setState] = useState<'reading' | 'not-it' | null>(null);
  const isNeeded = missing.length > 0;
  return (
    <div className="flex flex-col items-start gap-2">
      {isNeeded ? (
        <p className="text-sm text-foreground" data-testid="publication-files-missing">
          {t('filesMissing', { names: missing.join(', '), n: missing.length })}
        </p>
      ) : null}
      {state === 'not-it' ? (
        <p role="alert" className="text-sm text-destructive-text">
          {t('filesNotIt')}
        </p>
      ) : null}
      <Button
        variant={isNeeded ? 'default' : 'outline'}
        size="md"
        disabled={state === 'reading'}
        onClick={() => {
          setState('reading');
          void placeFiles(id).then((placed) => setState(placed === 0 ? 'not-it' : null));
        }}
        data-testid="publication-choose-files"
      >
        {state === 'reading' ? tCompose('fileHashing') : t('chooseFiles')}
      </Button>
    </div>
  );
}

// What continues a publication, or what has to be done first.
function ContinueForm({
  publication,
  overview,
}: {
  readonly publication: PublicationDto_Serialize;
  readonly overview: PublicationOverviewDto;
}): ReactElement {
  const t = useTranslations('publication');
  const tCompose = useTranslations('compose');
  const isLocked = useLockStore(selectSensitiveDisabled);
  const resume = usePublicationsStore((s) => s.resume);
  const [isAsking, setIsAsking] = useState(false);
  const [typed, setTyped] = useState(NOTHING_TYPED);

  const need = overview.needs_passphrase;
  const isMismatch = need === 'new' && typed.again.length > 0 && typed.first !== typed.again;
  const isReady =
    need === 'no' || (typed.first.length > 0 && (need === 'same' || typed.first === typed.again));

  if (isLocked) {
    return (
      <Button variant="default" size="md" onClick={askToUnlock} data-testid="publication-unlock">
        {t('unlockToContinue')}
      </Button>
    );
  }

  const onSubmit = (event: FormEvent): void => {
    event.preventDefault();
    if (!isReady || isAsking) return;
    setIsAsking(true);
    void resume(publication, overview.price_usd_micros, need === 'no' ? null : typed.first).finally(
      () => setIsAsking(false),
    );
    setTyped(NOTHING_TYPED);
  };

  return (
    <form onSubmit={onSubmit} className="flex flex-col gap-3">
      {need !== 'no' ? (
        <PassphraseField
          isNew={need === 'new'}
          label={need === 'new' ? tCompose('passphraseLabel') : t('passphraseSame')}
          value={typed.first}
          onChange={(first) => setTyped({ ...typed, first })}
          testId="publication-passphrase"
        />
      ) : null}
      {need === 'new' ? (
        <PassphraseField
          isNew
          label={tCompose('passphraseConfirmLabel')}
          value={typed.again}
          onChange={(again) => setTyped({ ...typed, again })}
          testId="publication-passphrase-again"
        />
      ) : null}
      {isMismatch ? (
        <p role="alert" className="text-xs text-destructive-text">
          {tCompose('passphraseMismatch')}
        </p>
      ) : null}
      <Button
        type="submit"
        variant="default"
        size="md"
        disabled={!isReady || isAsking}
        data-testid="publication-continue"
      >
        {t('continue')}
      </Button>
    </form>
  );
}

export function UnfinishedPublication({
  publication,
}: {
  readonly publication: PublicationDto_Serialize;
}): ReactElement {
  const t = useTranslations('publication');
  const tCompose = useTranslations('compose');
  const locale = useLocale();
  const titleOf = usePublicationTitle();
  const openSettings = useRouteStore((s) => s.openSettings);
  const refused = usePublicationsStore((s) => s.refused[publication.id]);
  const isLocked = useLockStore(selectSensitiveDisabled);
  // A lock takes away what was typed before it.
  const locks = useLockStore((s) => s.locks);
  const [isGivingUp, setIsGivingUp] = useState(false);
  const { overview, state, reason, wish } = publication;
  const identities = useIdentities();
  const { nameFor } = useIdentityLabels();
  const index = identities.findIndex((one) => one.identity_id === publication.identity_id);
  const publishedAs = index === -1 ? null : nameFor(identities[index]!.identity_id, index);
  const money = (micros: string): string => formatUsdBreakdownMicros(micros, locale);
  const { paid, known } = paidOf(overview);

  const isStopped = state === 'stopped';
  const isDamaged = overview === null || reason === 'record-damaged';
  const isMissingFiles = overview !== null && overview.missing_files.length > 0;
  const stoppedBy = reason !== null ? publicationProblem(reason) : STOPPED_BY[wish];
  const why =
    state === 'asking'
      ? t('asking', { wish, locked: isLocked ? 'yes' : 'no' })
      : overview === null
        ? t('problem', { reason: 'damaged' })
        : isStopped
          ? t('problem', { reason: stoppedBy })
          : null;
  const inSettings = [refused, reason].some(
    (code) => code !== undefined && code !== null && isPutInOrderInSettings(code),
  );

  return (
    <section
      className="flex flex-col gap-4 rounded-lg border border-border bg-card p-4"
      data-testid="unfinished-publication"
      data-state={state}
      data-reason={reason ?? undefined}
    >
      <div className="flex items-start justify-between gap-3">
        <h3 className="min-w-0 break-words text-base font-medium text-foreground">
          {titleOf(overview)}
        </h3>
        <span className="shrink-0">
          <PublicationState publication={publication} />
        </span>
      </div>

      {why !== null ? <p className="text-sm text-foreground">{why}</p> : null}
      {state === 'running' ? <PublicationProgress id={publication.id} /> : null}

      <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm">
        {overview !== null && overview.records > 1 ? (
          <>
            <dt className="text-muted-foreground">{t('recordsLabel')}</dt>
            <dd className="text-foreground">
              {t('recordsDone', {
                done: overview.records_done,
                records: overview.records,
                failed: overview.records_failed,
              })}
            </dd>
          </>
        ) : null}
        {overview !== null ? (
          <>
            <dt className="text-muted-foreground">{t('priceLabel')}</dt>
            <dd className="text-foreground" data-testid="publication-price">
              {known === 'nothing'
                ? money(overview.price_usd_micros)
                : t('pricePaid', {
                    known,
                    price: money(overview.price_usd_micros),
                    paid: money(paid),
                  })}
            </dd>
          </>
        ) : null}
        {publication.gateway !== '' ? (
          <>
            <dt className="text-muted-foreground">{t('gatewayLabel')}</dt>
            <dd className="break-words text-foreground">{publication.gateway}</dd>
          </>
        ) : null}
        {publishedAs !== null ? (
          <>
            <dt className="text-muted-foreground">{tCompose('identityLabel')}</dt>
            <dd className="break-words text-foreground">{publishedAs}</dd>
          </>
        ) : null}
      </dl>

      {isStopped && overview !== null && !isDamaged ? (
        <>
          {/* It is what stopped it, or stands beside that until the user goes on. */}
          {wish === 'unknown' && reason !== null ? (
            <Notice testId="publication-restored">{t('problem', { reason: 'restored' })}</Notice>
          ) : null}
          {overview.is_dearer ? (
            <Notice testId="publication-dearer">
              {t('dearer', { price: money(overview.price_usd_micros) })}
            </Notice>
          ) : null}
          {publication.is_on_another_account ? (
            <Notice testId="publication-another-account">
              {t(overview.is_unanswered ? 'anotherAccountUnanswered' : 'anotherAccount')}
            </Notice>
          ) : null}
          {overview.at_most_usd_micros !== overview.price_usd_micros ? (
            <p className="text-sm text-muted-foreground" data-testid="publication-at-most">
              {tCompose('confirmAtMost', { limit: money(overview.at_most_usd_micros) })}
            </p>
          ) : null}
        </>
      ) : null}

      {refused !== undefined ? (
        <p role="alert" className="text-sm text-destructive-text" data-refused={refused}>
          {t('problem', { reason: publicationProblem(refused) })}
        </p>
      ) : null}

      {state !== 'running' ? (
        <div className="flex flex-col gap-2 sm:flex-row sm:flex-wrap sm:items-end">
          {isStopped && overview !== null && !isDamaged ? (
            <>
              {isMissingFiles ? null : (
                <ContinueForm key={locks} publication={publication} overview={overview} />
              )}
              {isMissingFiles || reason === 'file-unavailable' || reason === 'file-changed' ? (
                <ChooseFiles id={publication.id} missing={overview.missing_files} />
              ) : null}
            </>
          ) : null}
          {inSettings ? (
            <Button
              variant="outline"
              size="md"
              onClick={() => openSettings('gateways')}
              data-testid="publication-settings"
            >
              {tCompose('ctaOpenSettings')}
            </Button>
          ) : null}
          <Button
            variant="outline"
            size="md"
            onClick={() => setIsGivingUp(true)}
            data-testid="publication-give-up"
          >
            {t('giveUpAsk')}
          </Button>
        </div>
      ) : null}
      <GiveUpDialog publication={publication} isOpen={isGivingUp} onOpenChange={setIsGivingUp} />
    </section>
  );
}
