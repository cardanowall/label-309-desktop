// The first steps of a new user: a vault, an identity in it, a gateway, and an API key for
// it. Each is done right here, with the same dialogs as everywhere else. A backup from
// another device can bring all of that at once.
//
// Three of them have to be done before the app is of use. The key is needed only to publish,
// so nobody is kept here for it.

import { useQueryClient } from '@tanstack/react-query';
import { Check } from 'lucide-react';
import type { ReactElement, ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import { useChooseBackup } from './backup/use-choose-backup';
import { useGatewayDialogs } from './gateway-dialogs';
import { IdentityActions } from './identity-actions';
import { SinglePaneFrame } from './list-detail-frame';
import { Button } from './ui/button';
import { UntilLock } from './until-lock';
import { readIdentitiesAgain } from '../hooks/read-identities-again';
import { useOnboardingState, type OnboardingStep } from '../hooks/use-onboarding';
import { cn } from '../lib/cn';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { useRouteStore } from '../stores/route-store';
import { askToUnlock } from '../stores/unlock-store';

type StepState = 'done' | 'current' | 'pending';

const STATE_LABELS = {
  done: 'stepDone',
  current: 'stepCurrent',
  pending: 'stepPending',
} as const satisfies Record<StepState, string>;

function Step({
  number,
  state,
  testId,
  title,
  body,
  children,
}: {
  readonly number: number;
  readonly state: StepState;
  readonly testId: string;
  readonly title: string;
  readonly body: string;
  // What does it, while it is not done.
  readonly children: ReactNode;
}): ReactElement {
  const t = useTranslations('getStarted');
  return (
    <li data-testid={testId} data-step-state={state} className="flex gap-3 px-4 py-3.5">
      <span
        role="img"
        aria-label={t(STATE_LABELS[state])}
        className={cn(
          'flex size-6 shrink-0 items-center justify-center rounded-full text-xs font-semibold tabular-nums',
          state === 'done'
            ? 'bg-success/15 text-success-text'
            : state === 'current'
              ? 'bg-primary text-primary-foreground'
              : 'bg-foreground/6 text-muted-foreground',
        )}
      >
        {state === 'done' ? <Check size={14} aria-hidden="true" /> : number}
      </span>
      <div className="flex min-w-0 flex-1 flex-col gap-2.5">
        <div className="flex flex-col gap-0.5">
          <h2
            className={cn(
              'text-sm leading-6 font-semibold',
              state === 'done' ? 'text-muted-foreground' : 'text-foreground',
            )}
          >
            {title}
          </h2>
          {state === 'done' ? null : (
            <p className="text-sm text-pretty text-muted-foreground">{body}</p>
          )}
        </div>
        {state === 'done' ? null : children}
      </div>
    </li>
  );
}

export function GetStartedView(): ReactElement {
  const t = useTranslations('getStarted');
  const tVault = useTranslations('vault');
  const tChrome = useTranslations('chrome');
  const tGateways = useTranslations('gateways');
  const tBackup = useTranslations('backup');
  const { steps, active, completedCount, coreTotal } = useOnboardingState();
  const navigate = useRouteStore((s) => s.navigate);
  const isOpen = useLockStore((s) => s.unlocked);
  const gateway = useProviderStore((s) => s.active);
  const queryClient = useQueryClient();
  const { add, setKey, dialogs } = useGatewayDialogs();
  const restore = useChooseBackup();

  const stateOf = (id: OnboardingStep['id']): StepState => {
    const step = steps.find((one) => one.id === id);
    return step?.done === true ? 'done' : step?.current === true ? 'current' : 'pending';
  };
  const hasVault = stateOf('vault') === 'done';
  const doIt = (id: OnboardingStep['id'], label: string, onClick: () => void): ReactElement => (
    <Button
      variant={stateOf(id) === 'current' ? 'default' : 'outline'}
      size="sm"
      className="w-fit"
      onClick={onClick}
      data-testid={`get-started-${id}-action`}
    >
      {label}
    </Button>
  );

  return (
    <SinglePaneFrame ariaLabel={t('title')}>
      <div
        className="mx-auto flex w-full max-w-2xl flex-col gap-4 px-6 py-5"
        data-testid="get-started-view"
        data-onboarding-active={active}
      >
        <div className="flex flex-col gap-1">
          <p className="text-sm text-pretty text-muted-foreground">{t('intro')}</p>
          <p
            role="status"
            className="text-sm font-medium text-foreground"
            data-testid="get-started-progress"
          >
            {t('progress', { done: completedCount, total: coreTotal })}
          </p>
        </div>

        {active ? null : (
          <div
            data-testid="get-started-all-set"
            className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border border-success/40 bg-success/10 px-4 py-3"
          >
            <div className="flex min-w-48 flex-1 flex-col">
              <span className="text-sm font-semibold text-foreground">{t('allSetTitle')}</span>
              <span className="text-sm text-muted-foreground">{t('allSetBody')}</span>
            </div>
            <Button
              size="sm"
              onClick={() => navigate('compose')}
              data-testid="get-started-compose-action"
            >
              {t('allSetAction')}
            </Button>
          </div>
        )}

        <ol className="divide-y divide-border/60 rounded-lg border border-border bg-card">
          <Step
            number={1}
            state={stateOf('vault')}
            testId="get-started-step-vault"
            title={t('stepVaultTitle')}
            body={t('stepVaultBody')}
          >
            {doIt('vault', tVault('createSubmit'), askToUnlock)}
          </Step>
          <Step
            number={2}
            state={stateOf('identity')}
            testId="get-started-step-identity"
            title={t('stepIdentityTitle')}
            body={t('stepIdentityBody')}
          >
            {/* It goes into the vault, so that comes first. */}
            {!hasVault ? null : isOpen ? (
              <UntilLock>
                <IdentityActions onChanged={() => void readIdentitiesAgain(queryClient)} />
              </UntilLock>
            ) : (
              doIt('identity', tChrome('unlockAction'), askToUnlock)
            )}
          </Step>
          <Step
            number={3}
            state={stateOf('provider')}
            testId="get-started-step-provider"
            title={t('stepProviderTitle')}
            body={t('stepProviderBody')}
          >
            {doIt('provider', tGateways('add'), add)}
          </Step>
          <Step
            number={4}
            state={stateOf('apiKey')}
            testId="get-started-step-apiKey"
            title={t('stepKeyTitle')}
            body={t('stepKeyBody')}
          >
            {gateway === null ? null : doIt('apiKey', tGateways('addKey'), () => setKey(gateway))}
          </Step>
        </ol>
        {active ? (
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <p className="min-w-40 flex-1 text-sm text-pretty text-muted-foreground">
              {tBackup('startHint')}
            </p>
            <Button variant="outline" size="sm" onClick={restore} data-testid="backup-restore-open">
              {tBackup('startAction')}
            </Button>
          </div>
        ) : null}
      </div>
      {dialogs}
    </SinglePaneFrame>
  );
}
