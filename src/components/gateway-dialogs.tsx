// The dialogs that connect a gateway, change how it is connected, and give it its API key.
//
// A key is only ever written: the core keeps it in the keychain and tells no more than that
// there is one. Here it is in the form it is typed into, until it is sent off or the form is
// closed, or the vault is. The system asks the user before one is kept, so a refusal is their own.

import { type FormEvent, type ReactElement, type ReactNode, useId, useState } from 'react';
import { useTranslations } from 'use-intl';

import type { IpcErrorCode, ProviderDto_Serialize as Gateway } from '../bindings';
import { useIsShown } from '../hooks/use-is-shown';
import {
  gatewayHost,
  isGatewayAddress,
  isSameGateway,
  showsKeyToOthers,
} from '../lib/gateway-address';
import { isOk } from '../lib/ipc';
import { useProviderStore } from '../stores/provider';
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
import { Notice } from './ui/notice';
import { UntilLock } from './until-lock';

const PROBLEMS: Partial<Record<IpcErrorCode, string>> = {
  'gateway-in-use': 'inUse',
  'gateway-address-invalid': 'badAddress',
  'gateway-not-encrypted': 'notEncrypted',
  'keychain-unavailable': 'keychain',
  'confirmation-denied': 'declined',
};

// Why a gateway was not changed: a word about it, for the text `gateways.problem`.
export function gatewayProblem(code: IpcErrorCode): string {
  return PROBLEMS[code] ?? 'other';
}

function Problem({
  code,
  isOfKey = false,
}: {
  readonly code: IpcErrorCode | null;
  // Whether it is about the key itself, and not about the gateway.
  readonly isOfKey?: boolean;
}): ReactElement | null {
  const t = useTranslations('gateways');
  if (code === null) return null;
  const isDeclined = code === 'confirmation-denied';
  const reason = isOfKey && code === 'invalid-params' ? 'badKey' : gatewayProblem(code);
  return (
    <p
      role={isDeclined ? 'status' : 'alert'}
      data-testid="gateway-problem"
      data-error-code={code}
      className={isDeclined ? 'text-sm text-muted-foreground' : 'text-sm text-destructive-text'}
    >
      {t('problem', { reason })}
    </p>
  );
}

function Field({
  label,
  hint,
  children,
}: {
  readonly label: string;
  readonly hint?: string;
  readonly children: (hintId: string | undefined) => ReactNode;
}): ReactElement {
  const id = useId();
  const hintId = hint === undefined ? undefined : id;
  return (
    <div className="flex flex-col gap-1.5">
      <label className="flex flex-col gap-1.5 text-sm">
        <span className="font-medium text-foreground">{label}</span>
        {children(hintId)}
      </label>
      {hint === undefined ? null : (
        <span id={id} className="text-xs text-muted-foreground">
          {hint}
        </span>
      )}
    </div>
  );
}

function KeyInput({
  value,
  onChange,
  hintId,
  autoFocus = false,
}: {
  readonly value: string;
  readonly onChange: (value: string) => void;
  readonly hintId: string | undefined;
  readonly autoFocus?: boolean;
}): ReactElement {
  return (
    <Input
      type="password"
      autoComplete="off"
      spellCheck={false}
      autoFocus={autoFocus}
      value={value}
      onChange={(event) => onChange(event.target.value)}
      aria-describedby={hintId}
      data-testid="gateway-key"
      className="font-mono"
    />
  );
}

// A new gateway, or another name and address for one that is there.
function GatewayForm({
  gateway,
  onDone,
}: {
  readonly gateway: Gateway | null;
  // `withoutKey` is there when it was saved but its key was not.
  readonly onDone: (withoutKey?: {
    readonly gateway: Gateway;
    readonly problem: IpcErrorCode;
  }) => void;
}): ReactElement {
  const t = useTranslations('gateways');
  const tConfirm = useTranslations('confirm');
  const add = useProviderStore((s) => s.addProvider);
  const update = useProviderStore((s) => s.updateProvider);
  const keepKey = useProviderStore((s) => s.setProviderKey);
  const [address, setAddress] = useState(gateway?.base_url ?? '');
  const [name, setName] = useState(gateway?.label ?? '');
  const [key, setKey] = useState('');
  const [wasLeft, setWasLeft] = useState(false);
  const [isBusy, setIsBusy] = useState(false);
  const [problem, setProblem] = useState<IpcErrorCode | null>(null);
  const isShown = useIsShown();
  const isUsable = isGatewayAddress(address);
  const isWrong = wasLeft && address.trim() !== '' && !isUsable;
  const losesKey =
    gateway?.has_key === true && isUsable && !isSameGateway(gateway.base_url, address);

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (isBusy || !isUsable) return;
    setIsBusy(true);
    setProblem(null);
    const input = { label: name.trim() || gatewayHost(address), base_url: address.trim() };
    const saved = await (gateway === null ? add(input) : update(gateway.id, input));
    // Who has closed the form is asked nothing more, not even whether to keep the key.
    if (!isShown.current) return;
    if (!isOk(saved)) {
      setIsBusy(false);
      setProblem(saved.error.code);
      return;
    }
    const typed = key.trim();
    setKey('');
    if (typed === '') {
      onDone();
      return;
    }
    const kept = await keepKey(saved.data.id, typed);
    onDone(isOk(kept) ? undefined : { gateway: saved.data, problem: kept.error.code });
  };

  return (
    <form
      onSubmit={(event) => void submit(event)}
      className="flex flex-col gap-4"
      data-testid="gateway-form"
      data-mode={gateway === null ? 'add' : 'edit'}
    >
      <DialogHeader>
        <DialogTitle>{t(gateway === null ? 'add' : 'editTitle')}</DialogTitle>
        {gateway === null ? <DialogDescription>{t('addHint')}</DialogDescription> : null}
      </DialogHeader>
      <Field label={t('addressLabel')} hint={t('addressHint')}>
        {(hintId) => (
          <Input
            type="text"
            autoFocus
            autoComplete="off"
            spellCheck={false}
            value={address}
            onChange={(event) => setAddress(event.target.value)}
            onBlur={() => setWasLeft(true)}
            placeholder="https://"
            aria-invalid={isWrong}
            aria-describedby={hintId}
            data-testid="gateway-address"
            className="font-mono"
          />
        )}
      </Field>
      {isWrong ? (
        <p
          role="alert"
          className="text-sm text-destructive-text"
          data-testid="gateway-address-problem"
        >
          {t('problem', { reason: 'badAddress' })}
        </p>
      ) : null}
      <Field label={t('nameLabel')}>
        {() => (
          <Input
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={gatewayHost(address)}
            data-testid="gateway-name"
          />
        )}
      </Field>
      {gateway === null ? (
        <Field
          label={t('keyLabel')}
          hint={key === '' ? t('keyOptionalHint') : tConfirm('willPrompt')}
        >
          {(hintId) => <KeyInput value={key} onChange={setKey} hintId={hintId} />}
        </Field>
      ) : null}
      {showsKeyToOthers(address) ? (
        <Notice testId="gateway-unencrypted">{t('unencrypted')}</Notice>
      ) : null}
      {losesKey ? <Notice testId="gateway-loses-key">{t('losesKey')}</Notice> : null}
      <Problem code={problem} />
      <DialogFooter>
        <Button type="submit" disabled={isBusy || !isUsable} data-testid="gateway-save">
          {t(gateway === null ? 'addSubmit' : 'save')}
        </Button>
      </DialogFooter>
    </form>
  );
}

function KeyForm({
  gateway,
  lastProblem,
  onDone,
}: {
  readonly gateway: Gateway;
  // Why the key that was just typed was not kept.
  readonly lastProblem: IpcErrorCode | null;
  readonly onDone: () => void;
}): ReactElement {
  const t = useTranslations('gateways');
  const tConfirm = useTranslations('confirm');
  const keepKey = useProviderStore((s) => s.setProviderKey);
  const [key, setKey] = useState('');
  const [isBusy, setIsBusy] = useState(false);
  const [problem, setProblem] = useState(lastProblem);
  const typed = key.trim();

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (isBusy || typed === '') return;
    setIsBusy(true);
    setProblem(null);
    setKey('');
    const kept = await keepKey(gateway.id, typed);
    setIsBusy(false);
    if (isOk(kept)) onDone();
    else setProblem(kept.error.code);
  };

  return (
    <form
      onSubmit={(event) => void submit(event)}
      className="flex flex-col gap-4"
      data-testid="gateway-key-form"
    >
      <DialogHeader>
        <DialogTitle>{t('keyTitle', { name: gateway.label })}</DialogTitle>
        <DialogDescription>{t('keyHint')}</DialogDescription>
      </DialogHeader>
      <Field label={t('keyLabel')} hint={tConfirm('willPrompt')}>
        {(hintId) => <KeyInput autoFocus value={key} onChange={setKey} hintId={hintId} />}
      </Field>
      {showsKeyToOthers(gateway.base_url) ? (
        <Notice testId="gateway-unencrypted">{t('unencrypted')}</Notice>
      ) : null}
      <Problem code={problem} isOfKey />
      <DialogFooter>
        <Button type="submit" disabled={isBusy || typed === ''} data-testid="gateway-key-save">
          {t('save')}
        </Button>
      </DialogFooter>
    </form>
  );
}

type Opened =
  | { readonly form: 'gateway'; readonly gateway: Gateway | null }
  | { readonly form: 'key'; readonly gateway: Gateway; readonly problem: IpcErrorCode | null };

export function useGatewayDialogs(): {
  readonly add: () => void;
  readonly edit: (gateway: Gateway) => void;
  readonly setKey: (gateway: Gateway) => void;
  // They go into the screen that opens them.
  readonly dialogs: ReactElement;
} {
  const tVault = useTranslations('vault');
  const [opened, setOpened] = useState<Opened | null>(null);
  const close = (): void => setOpened(null);
  // What was saved may come back when the user is in another of them already.
  const goOn = (from: Opened, to: Opened | null): void =>
    setOpened((now) => (now === from || (now === null && to !== null) ? to : now));
  return {
    add: () => setOpened({ form: 'gateway', gateway: null }),
    edit: (gateway) => setOpened({ form: 'gateway', gateway }),
    setKey: (gateway) => setOpened({ form: 'key', gateway, problem: null }),
    dialogs: (
      <Dialog open={opened !== null} onOpenChange={close}>
        <DialogContent closeLabel={tVault('dialogClose')}>
          <UntilLock>
            {opened === null ? null : opened.form === 'gateway' ? (
              <GatewayForm
                gateway={opened.gateway}
                // The gateway is there now, so only its key has to be typed again.
                onDone={(withoutKey) =>
                  goOn(opened, withoutKey === undefined ? null : { form: 'key', ...withoutKey })
                }
              />
            ) : (
              <KeyForm
                gateway={opened.gateway}
                lastProblem={opened.problem}
                onDone={() => goOn(opened, null)}
              />
            )}
          </UntilLock>
        </DialogContent>
      </Dialog>
    ),
  };
}
