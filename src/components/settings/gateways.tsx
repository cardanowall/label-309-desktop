// The gateways the app is connected to. It publishes through one of them, the chosen one,
// and reads the new records from it.
//
// What a gateway says about itself is shown and never trusted with anything: every record
// is checked on this device.

import {
  KeyRound,
  Pencil,
  Plus,
  RefreshCw,
  Server,
  ShieldOff,
  Trash2,
  type LucideIcon,
} from 'lucide-react';
import { useEffect, useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { MoreActions, type Action } from '../actions';
import { gatewayProblem, useGatewayDialogs } from '../gateway-dialogs';
import { RowState, type StateTone } from '../row-state';
import { Button } from '../ui/button';
import { EmptyState } from '../ui/empty-state';
import { Notice } from '../ui/notice';
import type { IpcErrorCode, ProviderDto_Serialize as Gateway } from '../../bindings';
import { isOk, type CommandResult } from '../../lib/ipc';
import { formatUsdMicros } from '../../lib/money';
import { useLockStore } from '../../stores/lock-store';
import { balanceOf, useProviderStore } from '../../stores/provider';
import { useRouteStore } from '../../stores/route-store';

type Condition =
  'silent' | 'strange' | 'keyRejected' | 'noKey' | 'unchecked' | 'keyUnchecked' | 'ready';

const TONES: Record<Condition, StateTone> = {
  silent: 'bad',
  strange: 'bad',
  keyRejected: 'bad',
  noKey: 'unknown',
  unchecked: 'unknown',
  keyUnchecked: 'unknown',
  ready: 'good',
};

// What there is to say about a gateway: the first of the things that keep the user from
// publishing through it, as the last look at it found them.
function conditionOf({ probe, health, has_key: hasKey }: Gateway): Condition {
  if (probe !== null && !probe.conforming) return health === null ? 'silent' : 'strange';
  if (probe?.key_rejected === true) return 'keyRejected';
  if (!hasKey) return 'noKey';
  if (probe === null) return 'unchecked';
  // While the vault is closed the app has no key to look at it with.
  const isAccepted = probe.checks.some(
    ({ id, verdict }) => id === 'balance-auth' && verdict === 'pass',
  );
  return isAccepted ? 'ready' : 'keyUnchecked';
}

// The networks are called what they are called everywhere.
const NETWORKS: Readonly<Record<string, string>> = { preprod: 'Preprod', preview: 'Preview' };

function GatewayCard({
  gateway,
  onEdit,
  onSetKey,
}: {
  readonly gateway: Gateway;
  readonly onEdit: () => void;
  readonly onSetKey: () => void;
}): ReactElement {
  const t = useTranslations('gateways');
  const locale = useLocale();
  const balance = useProviderStore((s) => balanceOf(s, gateway));
  const { setActive, clearProviderKey, deleteProvider, probe, getBalance } =
    useProviderStore.getState();
  const goTo = useRouteStore((s) => s.navigate);
  const [isLooking, setIsLooking] = useState(false);
  const [problem, setProblem] = useState<IpcErrorCode | null>(null);

  const run = async (change: Promise<CommandResult<unknown>>): Promise<void> => {
    setProblem(null);
    const result = await change;
    // Who does not confirm it knows that nothing was changed.
    if (!isOk(result) && result.error.code !== 'confirmation-denied') setProblem(result.error.code);
  };
  // The core follows the balance of the chosen one. The others have to be asked.
  const { id, account, has_key: hasKey } = gateway;
  // That takes the key, which is there only while the vault is open.
  const isOpen = useLockStore((s) => s.unlocked);
  useEffect(() => {
    if (hasKey && isOpen) void getBalance(id);
  }, [id, account, hasKey, isOpen, getBalance]);

  const look = async (): Promise<void> => {
    setIsLooking(true);
    if (hasKey && isOpen) void getBalance(id);
    await run(probe(id));
    setIsLooking(false);
  };

  const condition = conditionOf(gateway);
  const network = gateway.health?.network ?? 'mainnet';
  const action = (
    id: string,
    label: string,
    icon: LucideIcon,
    act: () => void,
    more: Partial<Action> = {},
  ): Action => ({ id: `gateway-${id}`, label, icon, run: act, ...more });
  const setKey = action('key', t(hasKey ? 'changeKey' : 'addKey'), KeyRound, onSetKey);
  const needsKey = condition === 'noKey' || condition === 'keyRejected';
  return (
    <li
      data-testid={`gateway-${id}`}
      data-chosen={gateway.is_active}
      className="flex flex-col gap-2 rounded-lg border border-border bg-card px-4 py-3"
    >
      <div className="flex items-start gap-3">
        <div className="flex min-w-0 flex-1 flex-col">
          <span className="truncate text-sm font-semibold text-foreground">{gateway.label}</span>
          <span className="truncate font-mono text-xs leading-5 text-muted-foreground">
            {gateway.base_url}
          </span>
        </div>
        {balance === null ? null : (
          <span
            className="shrink-0 text-sm font-medium tabular-nums text-foreground"
            title={t('balance')}
            data-testid="gateway-balance"
          >
            {formatUsdMicros(balance, locale)}
          </span>
        )}
        <MoreActions
          actions={[
            action('look', t('look'), RefreshCw, () => void look()),
            setKey,
            ...(hasKey
              ? [
                  action(
                    'remove-key',
                    t('removeKey'),
                    ShieldOff,
                    () => void run(clearProviderKey(id)),
                  ),
                ]
              : []),
            action('edit', t('edit'), Pencil, onEdit),
            action('remove', t('remove'), Trash2, () => void run(deleteProvider(id)), {
              isDestructive: true,
              startsGroup: true,
            }),
          ]}
        />
      </div>
      <div className="flex min-h-7 flex-wrap items-center gap-x-4 gap-y-2">
        {gateway.is_active ? (
          <RowState tone="done" state="chosen">
            {t('chosen')}
          </RowState>
        ) : null}
        <span role="status">
          {isLooking ? (
            <RowState tone="waiting" state="looking">
              {t('looking')}
            </RowState>
          ) : (
            <RowState tone={TONES[condition]} state={condition}>
              {t('condition', { condition })}
            </RowState>
          )}
        </span>
        <div className="ml-auto flex items-center gap-2">
          {needsKey ? (
            <Button
              variant="outline"
              size="sm"
              onClick={setKey.run}
              data-testid="gateway-key-offer"
            >
              {setKey.label}
            </Button>
          ) : null}
          {gateway.is_active ? null : (
            <Button
              variant="outline"
              size="sm"
              onClick={() => void run(setActive(id))}
              data-testid="gateway-choose"
            >
              {t('choose')}
            </Button>
          )}
        </div>
      </div>
      {network === 'mainnet' ? null : (
        <p
          className="text-xs text-warning-text"
          data-testid="gateway-test-network"
          data-network={network}
        >
          {t('testNetwork', { network: NETWORKS[network] ?? network })}
        </p>
      )}
      {problem === null ? null : (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
          <p
            role="alert"
            className="text-sm text-destructive-text"
            data-testid="gateway-change-problem"
            data-error-code={problem}
          >
            {t('problem', { reason: gatewayProblem(problem) })}
          </p>
          {problem === 'gateway-in-use' ? (
            <Button
              variant="outline"
              size="sm"
              onClick={() => goTo('sent')}
              data-testid="gateway-to-sent"
            >
              {t('goToSent')}
            </Button>
          ) : null}
        </div>
      )}
    </li>
  );
}

export function GatewaySettings(): ReactElement | null {
  const t = useTranslations('gateways');
  const tConnectivity = useTranslations('connectivity');
  const gateways = useProviderStore((s) => s.providers);
  const isKnown = useProviderStore((s) => s.hydrated);
  const isUnreadable = useProviderStore((s) => s.isUnreadable);
  const { add, edit, setKey, dialogs } = useGatewayDialogs();
  if (!isKnown) {
    return isUnreadable ? (
      <div className="flex flex-col items-start gap-3">
        <Notice testId="gateways-unreadable">{t('unreadable')}</Notice>
        <Button
          variant="outline"
          size="sm"
          onClick={() => void useProviderStore.getState().refresh()}
          data-testid="gateways-read-again"
        >
          {tConnectivity('tryAgain')}
        </Button>
      </div>
    ) : null;
  }
  const addButton = (
    <Button
      variant={gateways.length === 0 ? 'default' : 'outline'}
      size="sm"
      className="w-fit"
      onClick={add}
      data-testid="gateway-add"
    >
      <Plus aria-hidden="true" />
      {t('add')}
    </Button>
  );
  return (
    <>
      {gateways.length === 0 ? (
        <EmptyState
          testId="gateways-empty"
          icon={<Server size={28} aria-hidden="true" className="text-muted-foreground" />}
          title={t('emptyTitle')}
          body={t('emptyBody')}
          action={addButton}
        />
      ) : (
        <>
          <ul className="flex flex-col gap-3" data-testid="gateways">
            {gateways.map((gateway) => (
              <GatewayCard
                key={gateway.id}
                gateway={gateway}
                onEdit={() => edit(gateway)}
                onSetKey={() => setKey(gateway)}
              />
            ))}
          </ul>
          {addButton}
        </>
      )}
      {dialogs}
    </>
  );
}
