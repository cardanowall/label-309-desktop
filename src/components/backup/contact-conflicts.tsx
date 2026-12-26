// The contacts who are here and in a backup, but not the same in both. Those here stay as
// they are unless the user says otherwise, one by one or for all of them.

import { useId, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { Fingerprint } from '../fingerprint';
import { Button } from '../ui/button';
import { Notice } from '../ui/notice';
import { RadioCard, RadioCards } from '../ui/radio-cards';
import type { ContactConflictDto_Serialize, ContactDto_Serialize } from '../../bindings';
import { verifiedVia } from '../../lib/verified-via';

const FIELDS = [
  { of: 'label', name: 'labelField' },
  { of: 'xwing_recipient', name: 'pqcAddressLabel' },
  { of: 'x25519_recipient', name: 'classicalAddressLabel' },
  { of: 'verified_via', name: 'verifiedLabel' },
  { of: 'notes', name: 'notesField' },
] as const satisfies ReadonlyArray<{ of: keyof ContactDto_Serialize; name: string }>;

type Field = (typeof FIELDS)[number]['of'];

const isDifferent = ({ here, archived }: ContactConflictDto_Serialize, of: Field): boolean =>
  (here[of] ?? '') !== (archived[of] ?? '');

// An address is too long to show, so it is its two ends: nobody can make another one with
// the same.
const ends = (address: string): string =>
  address.length > 40 ? `${address.slice(0, 20)}…${address.slice(-12)}` : address;

export function ContactConflicts({
  conflicts,
  replaced,
  onChange,
  disabled,
}: {
  readonly conflicts: readonly ContactConflictDto_Serialize[];
  // The signing keys of those who are to be as in the backup.
  readonly replaced: ReadonlySet<string>;
  readonly onChange: (replaced: ReadonlySet<string>) => void;
  readonly disabled: boolean;
}): ReactElement | null {
  const t = useTranslations('backup');
  if (conflicts.length === 0) return null;
  const isAddressDifferent = conflicts.some(
    (one) => isDifferent(one, 'xwing_recipient') || isDifferent(one, 'x25519_recipient'),
  );
  return (
    <section className="flex flex-col gap-3" data-testid="backup-conflicts">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-sm font-medium text-foreground">
          {t('conflicts', { n: conflicts.length })}
        </h3>
        {conflicts.length === 1 ? null : (
          <Button
            variant="ghost"
            size="sm"
            onClick={() => onChange(new Set(conflicts.map((one) => one.here.ed25519_pub)))}
            disabled={disabled || replaced.size === conflicts.length}
            data-testid="backup-conflicts-all"
          >
            {t('allBackup')}
          </Button>
        )}
      </div>
      {isAddressDifferent ? (
        <Notice testId="backup-conflicts-address">{t('conflictAddress')}</Notice>
      ) : null}
      {conflicts.map((conflict) => (
        <Conflict
          key={conflict.here.ed25519_pub}
          conflict={conflict}
          isReplaced={replaced.has(conflict.here.ed25519_pub)}
          onChange={(isReplaced) => {
            const next = new Set(replaced);
            if (isReplaced) next.add(conflict.here.ed25519_pub);
            else next.delete(conflict.here.ed25519_pub);
            onChange(next);
          }}
          disabled={disabled}
        />
      ))}
    </section>
  );
}

function Conflict({
  conflict,
  isReplaced,
  onChange,
  disabled,
}: {
  readonly conflict: ContactConflictDto_Serialize;
  readonly isReplaced: boolean;
  readonly onChange: (isReplaced: boolean) => void;
  readonly disabled: boolean;
}): ReactElement {
  const t = useTranslations('backup');
  const tContacts = useTranslations('contacts');
  const differences = FIELDS.filter(({ of }) => isDifferent(conflict, of));
  const say = (contact: ContactDto_Serialize, of: Field, field: string): string => {
    if (of === 'verified_via') {
      return t('field', { field, value: tContacts(verifiedVia(contact) ?? 'verifiedViaNone') });
    }
    const value = contact[of] ?? '';
    if (value === '') return t('field', { field, value: t('fieldEmpty') });
    // What the user has typed is quoted, so that nobody takes it for a word of the app. It is
    // shown whole: the difference may be anywhere in it.
    return of === 'label' || of === 'notes'
      ? t('fieldText', { field, value })
      : t('field', { field, value: ends(value) });
  };
  // What is the same in both is not said.
  const said = (contact: ContactDto_Serialize): string =>
    differences.map(({ of, name }) => say(contact, of, tContacts(name))).join('\n');
  return (
    <fieldset
      disabled={disabled}
      className="min-w-0 break-words whitespace-pre-line disabled:opacity-50"
      data-testid={`backup-conflict-${conflict.here.ed25519_pub}`}
    >
      {/* Two of them can have the same name, but not the same key. */}
      <legend className="mb-1.5 flex min-w-0 items-center gap-2 text-sm text-foreground">
        <Fingerprint value={conflict.here.fingerprint} size={20} className="shrink-0" decorative />
        <span className="min-w-0">{conflict.here.label}</span>
        <span className="font-mono text-xs text-muted-foreground">
          {conflict.here.ed25519_pub.slice(0, 16)}…
        </span>
      </legend>
      <RadioCards
        name={useId()}
        value={isReplaced ? 'backup' : 'here'}
        onChange={(chosen) => onChange(chosen === 'backup')}
      >
        <RadioCard
          value="here"
          title={t('asHere')}
          hint={said(conflict.here)}
          testId="backup-conflict-here"
        />
        <RadioCard
          value="backup"
          title={t('asBackup')}
          hint={said(conflict.archived)}
          testId="backup-conflict-backup"
        />
      </RadioCards>
    </fieldset>
  );
}
