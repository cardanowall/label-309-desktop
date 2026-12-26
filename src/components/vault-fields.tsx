// What the forms of the vault are made of: the choice of what opens it, and the fields
// for a passphrase. Used where a vault is created, opened, and where its protection is
// changed.
//
// A passphrase is held only in the state of the form it is typed into, which clears it
// when it is sent off. Until there is an answer nothing can be typed, so that what is
// typed for the next attempt is not lost with it.

import { type ReactElement, type RefObject, useId } from 'react';
import { useTranslations } from 'use-intl';

import type { UnlockMode } from '../bindings';
import { Input } from './ui/input';
import { RadioCard, RadioCards } from './ui/radio-cards';

// The core has the same rules and the last word; here they are told before anything is asked.
const MIN_PASSPHRASE_CHARACTERS = 8;
const MAX_PASSPHRASE_BYTES = 4096;

const MODES = [
  { value: 'passphrase', title: 'createModePassphrase', hint: 'createModePassphraseHint' },
  { value: 'keychain', title: 'createModeKeychain', hint: 'createModeKeychainHint' },
  { value: 'both', title: 'createModeBoth', hint: 'createModeBothHint' },
] as const satisfies ReadonlyArray<{ value: UnlockMode; title: string; hint: string }>;

export function ModePicker({
  mode,
  onChange,
  label,
  disabled,
}: {
  readonly mode: UnlockMode;
  readonly onChange: (mode: UnlockMode) => void;
  readonly label: string;
  readonly disabled: boolean;
}): ReactElement {
  const t = useTranslations('vault');
  return (
    <fieldset disabled={disabled} aria-label={label} className="min-w-0 disabled:opacity-50">
      <RadioCards name={useId()} value={mode} onChange={onChange}>
        {MODES.map(({ value, title, hint }) => (
          <RadioCard
            key={value}
            value={value}
            title={t(title)}
            hint={t(hint)}
            testId={`vault-mode-${value}`}
          />
        ))}
      </RadioCards>
    </fieldset>
  );
}

export function PassphraseField({
  label,
  value,
  onChange,
  isNew = false,
  isBusy = false,
  autoFocus = false,
  fieldRef,
  errorId,
  testId,
}: {
  readonly label: string;
  readonly value: string;
  readonly onChange: (value: string) => void;
  // Whether it is being chosen here, and not one that was chosen before.
  readonly isNew?: boolean;
  // Whether the form waits for an answer. The field keeps the focus meanwhile.
  readonly isBusy?: boolean;
  readonly autoFocus?: boolean;
  readonly fieldRef?: RefObject<HTMLInputElement | null>;
  // The text that says what is wrong with it, if anything is.
  readonly errorId?: string | undefined;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('vault');
  return (
    <label className="flex flex-col gap-1.5 text-sm">
      <span className="font-medium text-foreground">{label}</span>
      <Input
        ref={fieldRef}
        type="password"
        readOnly={isBusy}
        autoComplete={isNew ? 'new-password' : 'off'}
        autoFocus={autoFocus}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        placeholder={t('passphrasePlaceholder')}
        aria-invalid={errorId !== undefined}
        aria-describedby={errorId}
        data-testid={testId}
      />
    </label>
  );
}

// A new passphrase, typed twice.
export interface NewPassphrase {
  readonly first: string;
  readonly again: string;
}

export const NOTHING_TYPED: NewPassphrase = { first: '', again: '' };

export type NewPassphraseProblem =
  'passphraseTooShort' | 'passphraseTooLong' | 'passphraseMismatch';

export function newPassphraseProblem({ first, again }: NewPassphrase): NewPassphraseProblem | null {
  // Counted as the core uses it: in the one form in which it is the same however it was typed.
  const used = first.normalize('NFKC');
  if ([...used].length < MIN_PASSPHRASE_CHARACTERS) return 'passphraseTooShort';
  if (new TextEncoder().encode(used).length > MAX_PASSPHRASE_BYTES) return 'passphraseTooLong';
  return first === again ? null : 'passphraseMismatch';
}

export function NewPassphraseFields({
  value,
  onChange,
  label,
  isBusy,
  errorId,
}: {
  readonly value: NewPassphrase;
  readonly onChange: (value: NewPassphrase) => void;
  readonly label: string;
  readonly isBusy: boolean;
  readonly errorId?: string | undefined;
}): ReactElement {
  const t = useTranslations('vault');
  return (
    <>
      <PassphraseField
        isNew
        isBusy={isBusy}
        label={label}
        value={value.first}
        onChange={(first) => onChange({ ...value, first })}
        errorId={errorId}
        testId="vault-new-passphrase"
      />
      <PassphraseField
        isNew
        isBusy={isBusy}
        label={t('confirmPassphraseLabel')}
        value={value.again}
        onChange={(again) => onChange({ ...value, again })}
        errorId={errorId}
        testId="vault-new-passphrase-again"
      />
    </>
  );
}

// The line under a form that says what went wrong, with the id its fields refer to.
export function useFormError(text: string | null): {
  readonly errorId: string | undefined;
  readonly errorLine: ReactElement | null;
} {
  const id = useId();
  if (text === null) return { errorId: undefined, errorLine: null };
  return {
    errorId: id,
    errorLine: (
      <p id={id} role="alert" className="text-sm text-destructive-text">
        {text}
      </p>
    ),
  };
}
