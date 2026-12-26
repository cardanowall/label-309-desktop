// Decides between the app and the recovery screen.
//
// The window opens even when the core could not open the app's data: another copy
// is running, the disk is full, the database is damaged or was written by a newer
// version. Nothing of the app can work then, and the core refuses its commands,
// so the shell and its stores are not mounted at all. They mount once the data is
// open, whether that was at launch or after a way out was taken here.
//
// The first question is what makes the core open the data, so its answer can take
// a while: a large database is checked, and one from an older version is migrated.

import { FolderOpen, TriangleAlert } from 'lucide-react';
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactElement,
  type ReactNode,
} from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { NewVersionAction, useNewVersionText } from './new-version';
import { Button } from './ui/button';
import { WindowStrip } from './window-strip';
import {
  commands,
  type StartupProblem,
  type StartupStatus_Serialize,
  type UpdateStatus_Serialize,
} from '../bindings';
import { formatFileTime } from '../lib/block-time';
import { isOk, type CommandResult } from '../lib/ipc';
import { useUpdateStore } from '../stores/update-store';

// Why the app is not shown: a problem the core named, or no usable answer from it.
type Problem = StartupProblem | 'unknown';

// The catalog keys of each problem's title and explanation.
const PROBLEM_COPY = {
  'data-folder-in-use': { title: 'inUseTitle', body: 'inUseBody' },
  'data-folder-unavailable': { title: 'unavailableTitle', body: 'unavailableBody' },
  'disk-full': { title: 'diskFullTitle', body: 'diskFullBody' },
  'database-newer': { title: 'newerTitle', body: 'newerBody' },
  'database-damaged': { title: 'damagedTitle', body: 'damagedBody' },
  unknown: { title: 'unknownTitle', body: 'unknownBody' },
} as const satisfies Record<Problem, { title: string; body: string }>;

// The problems another database solves: the file itself is the reason, so its copy or a
// new one opens where it does not.
function isAboutTheDatabase(problem: Problem): boolean {
  return problem === 'database-newer' || problem === 'database-damaged';
}

// What a command answered, or `null` if it failed in any way. A core that cannot
// be reached rejects the call instead of answering with an error.
async function answerOf<T>(ask: () => Promise<CommandResult<T>>): Promise<T | null> {
  try {
    const result = await ask();
    return isOk(result) ? result.data : null;
  } catch {
    return null;
  }
}

// How long the window stays empty before it says that the data is being opened.
// Shorter openings, nearly all of them, go straight to the app without a flash.
const OPENING_NOTICE_DELAY_MS = 500;

export function StartupGate({ children }: { readonly children: ReactNode }): ReactElement {
  const [answer, setAnswer] = useState<StartupStatus_Serialize | 'pending' | null>('pending');

  useEffect(() => {
    let cancelled = false;
    void answerOf(() => commands.startupStatus()).then((status) => {
      if (!cancelled) setAnswer(status);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  if (answer === 'pending') return <OpeningNotice />;
  if (answer !== null && answer.problem === null) return <>{children}</>;
  return (
    <RecoveryScreen
      problem={answer?.problem ?? 'unknown'}
      dataFolder={answer?.data_folder ?? null}
      copySavedAt={answer?.copy_saved_at ?? null}
      onStatus={setAnswer}
    />
  );
}

function OpeningNotice(): ReactElement {
  const t = useTranslations('startup');
  const [late, setLate] = useState(false);

  useEffect(() => {
    const timer = setTimeout(() => setLate(true), OPENING_NOTICE_DELAY_MS);
    return () => clearTimeout(timer);
  }, []);

  return (
    <main className="flex h-screen flex-col bg-background text-foreground">
      <WindowStrip />
      <p
        role="status"
        className="m-auto px-6 text-sm text-muted-foreground"
        data-testid="startup-opening"
      >
        {late ? t('opening') : null}
      </p>
    </main>
  );
}

// A newer version of the app, which may open what this one does not.
function NewVersion({ status }: { readonly status: UpdateStatus_Serialize }): ReactElement {
  const t = useTranslations('updates');
  const text = useNewVersionText(status);
  return (
    <section
      aria-labelledby="startup-new-version"
      data-testid="startup-new-version"
      className="flex flex-col items-start gap-3 rounded-md border border-border bg-card p-5"
    >
      <h2 id="startup-new-version" className="text-base font-medium text-foreground">
        {t('label')}
      </h2>
      <p role="status" className="text-sm leading-relaxed text-foreground">
        {text}
      </p>
      <div className="flex flex-wrap items-center gap-3">
        <NewVersionAction status={status} />
      </div>
    </section>
  );
}

// What the last pressed button came to, when the screen is still here after it.
type Outcome = 'still' | 'folderFailed';

function RecoveryScreen({
  problem,
  dataFolder,
  copySavedAt,
  onStatus,
}: {
  readonly problem: Problem;
  readonly dataFolder: string | null;
  // When the copy that can be opened instead was saved, if there is one.
  readonly copySavedAt: string | null;
  readonly onStatus: (status: StartupStatus_Serialize) => void;
}): ReactElement {
  const t = useTranslations('startup');
  const locale = useLocale();
  const [busy, setBusy] = useState(false);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [version, setVersion] = useState<string | null>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  // Counts the presses, so that a slow answer to an earlier one does not speak for
  // the latest.
  const lastPress = useRef(0);
  const copy = PROBLEM_COPY[problem];
  const updates = useUpdateStore((s) => s.status);
  // The app that follows it otherwise is not there.
  useEffect(() => useUpdateStore.getState().follow(), []);

  // The heading takes focus when the screen appears and when the reason changes,
  // so a screen reader starts with what happened.
  useLayoutEffect(() => {
    headingRef.current?.focus();
  }, [problem]);

  useEffect(() => {
    let cancelled = false;
    void answerOf(() => commands.appVersion()).then((answer) => {
      if (!cancelled) setVersion(answer);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  // Starts a press and returns how its outcome is shown.
  const press = (): ((outcome: Outcome) => void) => {
    lastPress.current += 1;
    const thisPress = lastPress.current;
    setOutcome(null);
    return (reached) => {
      if (thisPress === lastPress.current) setOutcome(reached);
    };
  };

  const attempt = async (
    open: () => Promise<CommandResult<StartupStatus_Serialize>>,
  ): Promise<void> => {
    const show = press();
    setBusy(true);
    const status = await answerOf(open);
    setBusy(false);
    if (status === null || status.problem === problem) show('still');
    if (status !== null) onStatus(status);
  };

  const showFolder = async (): Promise<void> => {
    const show = press();
    const opened = await answerOf(async () => {
      const result = await commands.startupShowDataFolder();
      return isOk(result) ? { status: 'ok' as const, data: true } : result;
    });
    if (opened === null) show('folderFailed');
  };

  return (
    <main
      className="flex h-screen flex-col bg-background text-foreground"
      data-testid="startup-recovery"
      data-problem={problem}
    >
      <WindowStrip />
      <div className="flex min-h-0 flex-1 flex-col items-center scroll-area px-6 py-10">
        <div className="my-auto flex w-full max-w-xl flex-col gap-6">
          <header className="flex flex-col gap-3">
            <TriangleAlert aria-hidden="true" className="size-8 text-warning-text" />
            <h1
              ref={headingRef}
              tabIndex={-1}
              className="text-xl font-semibold text-foreground focus:outline-hidden"
            >
              {t(copy.title)}
            </h1>
            <p className="text-sm leading-relaxed text-foreground">{t(copy.body)}</p>
          </header>

          <div className="flex flex-wrap items-center gap-3">
            <Button
              disabled={busy}
              onClick={() => void attempt(() => commands.startupRetry())}
              data-testid="startup-retry"
            >
              {t('retry')}
            </Button>
            <Button
              variant="outline"
              onClick={() => void showFolder()}
              data-testid="startup-show-folder"
            >
              <FolderOpen aria-hidden="true" />
              {t('showFolder')}
            </Button>
            {/* Always present, so the text put into it is announced. */}
            <p role="status" className="text-sm text-foreground" data-outcome={outcome}>
              {outcome === null ? null : t(outcome)}
            </p>
          </div>

          {updates === null ? null : <NewVersion status={updates} />}

          {copySavedAt === null ? null : (
            <section
              aria-labelledby="startup-copy"
              className="flex flex-col items-start gap-3 rounded-md border border-border bg-card p-5"
            >
              <h2 id="startup-copy" className="text-base font-medium text-foreground">
                {t('copyTitle')}
              </h2>
              <p className="text-sm leading-relaxed text-foreground">
                {t('copyBody', { when: formatFileTime(Number(copySavedAt), locale) })}
              </p>
              <p className="text-sm leading-relaxed text-muted-foreground">
                {t('newDatabaseOldFile')}
              </p>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => void attempt(() => commands.startupUseCopy())}
                data-testid="startup-use-copy"
              >
                {t('copyAction')}
              </Button>
            </section>
          )}

          {isAboutTheDatabase(problem) ? (
            <section
              aria-labelledby="startup-new-database"
              className="flex flex-col items-start gap-3 rounded-md border border-border bg-card p-5"
            >
              <h2 id="startup-new-database" className="text-base font-medium text-foreground">
                {t('newDatabaseTitle')}
              </h2>
              <p className="text-sm leading-relaxed text-foreground">{t('newDatabaseKept')}</p>
              <p className="text-sm leading-relaxed text-foreground">{t('newDatabaseLost')}</p>
              <p className="text-sm leading-relaxed text-muted-foreground">
                {t('newDatabaseOldFile')}
              </p>
              <Button
                variant="outline"
                disabled={busy}
                onClick={() => void attempt(() => commands.startupUseNewDatabase())}
                data-testid="startup-new-database"
              >
                {t('newDatabaseAction')}
              </Button>
            </section>
          ) : null}

          <footer className="flex flex-col gap-1 text-xs text-muted-foreground">
            {dataFolder === null ? null : (
              <p>
                {t('dataFolder')}{' '}
                <span className="select-text break-all font-mono" data-testid="startup-data-folder">
                  {dataFolder}
                </span>
              </p>
            )}
            {version === null ? null : <p>{t('version', { version })}</p>}
          </footer>
        </div>
      </div>
    </main>
  );
}
