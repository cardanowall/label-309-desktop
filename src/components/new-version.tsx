// A new version of the app: what is known of it in words, and the next thing to do about it.
// The settings show it, and so does the recovery screen, where a newer version may be what
// helps.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './ui/button';
import { Progress } from './ui/progress';
import { commands, type UpdateStatus_Serialize } from '../bindings';
import { settled } from '../lib/ipc';
import { IS_MAC } from '../lib/platform';

const PROBLEM_TEXT = {
  unreachable: 'unreachable',
  refused: 'refused',
  not_installed: 'notInstalled',
  busy: 'busy',
} as const satisfies Record<NonNullable<UpdateStatus_Serialize['problem']>, string>;

export const STAGE_TEXT = {
  found: 'found',
  downloading: 'downloading',
  ready: 'ready',
  installing: 'installing',
} as const satisfies Record<Exclude<UpdateStatus_Serialize['stage']['kind'], 'none'>, string>;

// What is known, in a few sentences.
export function useNewVersionText(status: UpdateStatus_Serialize): string {
  const t = useTranslations('updates');
  const { stage, problem } = status;
  if (!status.replaces_itself) return t('byHand');
  if (stage.kind === 'none') {
    if (status.checking) return t('looking');
    if (problem !== null) return t(PROBLEM_TEXT[problem], { version: '' });
    return t(status.answered ? 'newest' : 'notLooked');
  }
  const { version } = stage;
  if (problem !== null) return t(PROBLEM_TEXT[problem], { version });
  // Every version is another app to the keychain of macOS, which asks before it lets one in.
  // Whoever does not expect that question says no to it.
  return t(STAGE_TEXT[stage.kind], { version, asks: IS_MAC ? 'yes' : 'no' });
}

// The core tells what became of each of these, so nobody waits for them here.
function AllVersions(): ReactElement {
  const t = useTranslations('updates');
  return (
    <Button
      variant="outline"
      size="sm"
      onClick={() => void settled(commands.openReleasesPage())}
      data-testid="update-all-versions"
    >
      {t('allVersions')}
    </Button>
  );
}

// What there is to do in each stage, and what it is called.
const NEXT_STEP = {
  none: { text: 'check', testId: 'update-check', take: commands.updateCheck },
  found: { text: 'download', testId: 'update-download', take: commands.updateDownload },
  downloading: { text: 'restart', testId: 'update-install', take: commands.updateInstall },
  ready: { text: 'restart', testId: 'update-install', take: commands.updateInstall },
  installing: { text: 'restart', testId: 'update-install', take: commands.updateInstall },
} as const satisfies Record<UpdateStatus_Serialize['stage']['kind'], object>;

// One button for all the steps, which stays where it is from one to the next. It is never
// `disabled` either: whoever got to it with the keyboard would be sent back to the beginning
// of the window, and would not find the next step.
export function NewVersionAction({
  status,
}: {
  readonly status: UpdateStatus_Serialize;
}): ReactElement {
  const t = useTranslations('updates');
  const { stage, problem } = status;
  if (!status.replaces_itself) return <AllVersions />;
  const step = NEXT_STEP[stage.kind];
  const version = stage.kind === 'none' ? '' : stage.version;
  const waits =
    stage.kind === 'none'
      ? status.checking
      : stage.kind === 'downloading' || stage.kind === 'installing';
  return (
    <>
      {/* The way that is left when this one is closed. */}
      {stage.kind === 'ready' && problem === 'not_installed' ? <AllVersions /> : null}
      {stage.kind === 'downloading' ? (
        <Progress
          value={stage.percent}
          aria-label={t('downloading', { version })}
          data-testid="update-progress"
          className="w-40"
        />
      ) : null}
      <Button
        variant={stage.kind === 'none' ? 'outline' : 'default'}
        size="sm"
        aria-disabled={waits}
        onClick={waits ? undefined : () => void settled(step.take())}
        data-testid={step.testId}
        className="aria-disabled:cursor-default aria-disabled:opacity-50"
      >
        {t(step.text, { version })}
      </Button>
    </>
  );
}
