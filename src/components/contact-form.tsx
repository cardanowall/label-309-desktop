// The form of a contact, to add one or to change one. The Contacts screen has it beside the
// list, the other screens in a dialog.
//
// A contact has a signing key, by which it is known, and addresses that records are sealed
// to. Nothing but the word of the user ties them together, and the form says so.

import { useId, useState, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import type { ContactDto_Serialize, ContactField } from '../bindings';
import { useIsShown } from '../hooks/use-is-shown';
import { cn } from '../lib/cn';
import {
  CHECKS,
  checkIn,
  contactInput,
  isOtherAddress,
  madeNow,
  needsNewCheck,
  wrongFields,
  type Check,
  type ContactFields,
} from '../lib/contact-fields';
import { isErr } from '../lib/ipc';
import { useContactsStore } from '../stores/contacts-store';
import { Button } from './ui/button';
import { Input } from './ui/input';
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from './ui/select';
import { Textarea } from './ui/textarea';

const CHECK_KEYS = {
  none: 'verifiedViaNone',
  manual: 'verifiedViaManual',
  in_person: 'verifiedViaInPerson',
  qr_handoff: 'verifiedViaQrHandoff',
} as const satisfies Record<Check, string>;

const WRONG_KEYS = {
  signing_key: 'signingKeyInvalid',
  classical_address: 'classicalAddressInvalid',
  pq_address: 'pqcAddressInvalid',
} as const satisfies Record<ContactField, string>;

// What kept the contact from being saved, apart from what the fields show themselves.
type Obstacle =
  { readonly kind: 'failed' } | { readonly kind: 'exists'; readonly contact: ContactDto_Serialize };

function KeyField({
  label,
  value,
  onChange,
  onLeave,
  placeholder,
  isFixed = false,
  isSaving,
  problem,
  hint = null,
  testId,
}: {
  readonly label: string;
  readonly value: string;
  readonly onChange: (typed: string) => void;
  readonly onLeave: () => void;
  readonly placeholder: string;
  readonly isFixed?: boolean;
  readonly isSaving: boolean;
  // What is wrong with it, or null.
  readonly problem: string | null;
  readonly hint?: string | null;
  readonly testId: string;
}): ReactElement {
  const noteId = useId();
  return (
    <div className="flex flex-col gap-1 text-sm">
      <label className="flex flex-col gap-1">
        <span className="font-medium text-foreground">{label}</span>
        <Input
          type="text"
          autoComplete="off"
          spellCheck={false}
          value={value}
          readOnly={isFixed || isSaving}
          onChange={(event) => onChange(event.target.value)}
          onBlur={onLeave}
          placeholder={placeholder}
          aria-invalid={problem !== null}
          aria-describedby={problem === null && hint === null ? undefined : noteId}
          data-testid={`${testId}-input`}
          className={cn('font-mono', isFixed && 'opacity-70')}
        />
      </label>
      {problem !== null ? (
        <p
          id={noteId}
          role="alert"
          data-testid={`${testId}-error`}
          className="text-xs text-destructive-text"
        >
          {problem}
        </p>
      ) : hint !== null ? (
        <p id={noteId} data-testid={`${testId}-hint`} className="text-xs text-muted-foreground">
          {hint}
        </p>
      ) : null}
    </div>
  );
}

function Note({
  testId,
  children,
}: {
  readonly testId: string;
  readonly children: ReactNode;
}): ReactElement {
  return (
    <p
      role="note"
      data-testid={testId}
      className="rounded-md bg-muted/50 px-3 py-2 text-xs text-muted-foreground"
    >
      {children}
    </p>
  );
}

export function ContactForm({
  existing,
  fields,
  onFields,
  intro,
  onSaved,
  onExisting,
  onCancel,
}: {
  // The contact that is changed, or null when one is added. Its signing key stays: with
  // another one it would be another contact.
  readonly existing: ContactDto_Serialize | null;
  readonly fields: ContactFields;
  readonly onFields: (fields: ContactFields) => void;
  // What the user has to know of the signing key, where they come from elsewhere.
  readonly intro?: string | undefined;
  // The contact is saved. `isShown` is false when the form was left meanwhile.
  readonly onSaved: (contact: ContactDto_Serialize, isShown: boolean) => void;
  // The user would rather change the contact that has this key already.
  readonly onExisting: (contact: ContactDto_Serialize) => void;
  readonly onCancel: () => void;
}): ReactElement {
  const t = useTranslations('contacts');
  const { add, change } = useContactsStore();
  const isEditing = existing !== null;

  // The fields that were left once. Until then nothing is said to be wrong with them.
  const [left, setLeft] = useState<ReadonlySet<ContactField>>(new Set());
  // The field that the core did not take, as long as nothing else is in it.
  const [refused, setRefused] = useState<ContactField | null>(null);
  const [obstacle, setObstacle] = useState<Obstacle | null>(null);
  const [isSaving, setIsSaving] = useState(false);
  const isShown = useIsShown();

  const type = (part: Partial<ContactFields>, field?: ContactField): void => {
    // It would be lost with the form, which goes when what was there is saved.
    if (isSaving) return;
    if (field === refused) setRefused(null);
    if (field === 'signing_key') setObstacle(null);
    onFields({ ...fields, ...part });
  };
  const leave = (field: ContactField): void => setLeft((now) => new Set([...now, field]));

  const wrong = wrongFields(fields);
  const canSave = fields.label.trim() !== '' && wrong.size === 0 && !isSaving;
  const problemOf = (field: ContactField): string | null =>
    (left.has(field) && wrong.has(field)) || refused === field ? t(WRONG_KEYS[field]) : null;

  const save = async (): Promise<void> => {
    if (!canSave) {
      // What is wrong with every field is said now.
      setLeft(new Set(wrong));
      return;
    }
    setIsSaving(true);
    setObstacle(null);
    setRefused(null);
    const result = await (isEditing ? change : add)(contactInput(fields, existing));
    if (isShown.current) setIsSaving(false);
    if (isErr(result)) setObstacle({ kind: 'failed' });
    else if (result.data.kind === 'saved') onSaved(result.data.contact, isShown.current);
    else if (result.data.kind === 'exists') setObstacle(result.data);
    else setRefused(result.data.field);
  };

  const addressHint = (typed: string, saved: string | null): string | null =>
    saved !== null && isOtherAddress(typed, saved) ? t('addressReplaced') : null;

  return (
    <form
      className="flex flex-col gap-4 p-6"
      data-testid="contact-form"
      data-mode={isEditing ? 'edit' : 'add'}
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
    >
      <h2 className="text-base font-medium text-foreground">
        {t(isEditing ? 'dialogEditTitle' : 'dialogAddTitle')}
      </h2>

      <label className="flex flex-col gap-1 text-sm">
        <span className="font-medium text-foreground">{t('labelField')}</span>
        <Input
          type="text"
          value={fields.label}
          readOnly={isSaving}
          onChange={(event) => type({ label: event.target.value })}
          placeholder={t('labelPlaceholder')}
          data-testid="contact-label-input"
        />
      </label>

      {intro === undefined ? null : <Note testId="contact-form-intro">{intro}</Note>}

      <KeyField
        label={t('signingKeyField')}
        value={fields.signingKey}
        isFixed={isEditing}
        isSaving={isSaving}
        onChange={(signingKey) => type({ signingKey }, 'signing_key')}
        onLeave={() => leave('signing_key')}
        placeholder={t('signingKeyPlaceholder')}
        problem={problemOf('signing_key')}
        testId="contact-signing-key"
      />
      <KeyField
        label={t('classicalAddressField')}
        value={fields.classical}
        isSaving={isSaving}
        onChange={(classical) => type({ classical }, 'classical_address')}
        onLeave={() => leave('classical_address')}
        placeholder={t('classicalAddressPlaceholder')}
        problem={problemOf('classical_address')}
        hint={addressHint(fields.classical, existing?.x25519_recipient ?? null)}
        testId="contact-classical"
      />
      <KeyField
        label={t('pqcAddressField')}
        value={fields.pqc}
        isSaving={isSaving}
        onChange={(pqc) => type({ pqc }, 'pq_address')}
        onLeave={() => leave('pq_address')}
        placeholder={t('pqcAddressPlaceholder')}
        problem={problemOf('pq_address')}
        hint={addressHint(fields.pqc, existing?.xwing_recipient ?? null)}
        testId="contact-pqc"
      />

      <div className="flex flex-col gap-1 text-sm">
        <label className="flex flex-col gap-1">
          <span className="font-medium text-foreground">{t('verifiedViaField')}</span>
          <Select
            value={checkIn(fields, existing)}
            disabled={isSaving}
            onValueChange={(check) => type({ check: madeNow(check as Check, fields) })}
          >
            <SelectTrigger
              className="h-9"
              aria-label={t('verifiedViaField')}
              data-testid="contact-verified-via"
            >
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {CHECKS.map((check) => (
                <SelectItem key={check} value={check}>
                  {t(CHECK_KEYS[check])}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </label>
        {needsNewCheck(fields, existing) ? (
          <p
            role="status"
            data-testid="contact-check-again"
            className="text-xs text-muted-foreground"
          >
            {t('checkAgain')}
          </p>
        ) : null}
      </div>

      <label className="flex flex-col gap-1 text-sm">
        <span className="font-medium text-foreground">{t('notesField')}</span>
        <Textarea
          value={fields.notes}
          readOnly={isSaving}
          onChange={(event) => type({ notes: event.target.value })}
          rows={3}
          placeholder={t('notesPlaceholder')}
          data-testid="contact-notes-input"
          className="resize-y"
        />
      </label>

      <Note testId="contact-pairing-disclaimer">{t('pairingDisclaimer')}</Note>

      {obstacle === null ? null : (
        <div role="alert" className="flex flex-col items-start gap-2 text-sm">
          <p
            data-testid="contact-submit-error"
            data-obstacle={obstacle.kind}
            className="text-destructive-text"
          >
            {obstacle.kind === 'failed'
              ? t('saveFailed')
              : t('alreadyThere', { name: obstacle.contact.label })}
          </p>
          {obstacle.kind === 'exists' ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => onExisting(obstacle.contact)}
              data-testid="contact-edit-existing"
            >
              {t('editExisting')}
            </Button>
          ) : null}
        </div>
      )}

      <div className="flex items-center gap-2">
        <Button
          type="submit"
          variant="default"
          size="sm"
          disabled={!canSave}
          aria-disabled={!canSave ? 'true' : undefined}
          data-testid="contact-save"
        >
          {t('save')}
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={onCancel}
          data-testid="contact-cancel"
        >
          {t('cancel')}
        </Button>
      </div>
    </form>
  );
}
