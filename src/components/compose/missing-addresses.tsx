// The recipients who have no address of the encryption the user prefers. What becomes of
// that is said here, and the address can be added.

import { useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import {
  addressOf,
  classifyRecipient,
  groupByKem,
  type Kem,
  type RecipientEntry,
} from '../../lib/recipients';
import { useComposeStore } from '../../stores/compose-store';
import { Button } from '../ui/button';
import { Input } from '../ui/input';

function MissingAddress({
  recipient,
  kem,
}: {
  readonly recipient: RecipientEntry;
  // The scheme they have no address of.
  readonly kem: Kem;
}): ReactElement {
  const t = useTranslations('compose');
  const attach = useComposeStore((s) => s.attachRecipientAddress);
  const recipients = useComposeStore((s) => s.recipients);
  const [typed, setTyped] = useState('');
  const address = typed.trim();
  // The same address twice would be paid for twice.
  const isTaken = recipients.some((one) => addressOf(one, kem) === address.toLowerCase());
  const isGood = classifyRecipient(address) === kem && !isTaken;
  const known = recipient.classical ?? recipient.pqc ?? '';
  const label = t('missingAddress', { kem, name: recipient.label ?? `${known.slice(0, 18)}…` });
  return (
    <form
      className="flex items-end gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (isGood) attach(recipient.id, address);
      }}
    >
      <label className="flex min-w-0 flex-1 flex-col gap-1 text-xs text-muted-foreground">
        <span className="truncate">{label}</span>
        <Input
          type="text"
          autoComplete="off"
          spellCheck={false}
          value={typed}
          onChange={(event) => setTyped(event.target.value)}
          placeholder={kem === 'x25519' ? 'age1…' : 'age1pqc1…'}
          aria-invalid={address.length > 0 && !isGood}
          data-testid="compose-missing-address"
          className="font-mono text-xs"
        />
      </label>
      <Button
        type="submit"
        variant="outline"
        size="md"
        disabled={!isGood}
        data-testid="compose-missing-address-add"
      >
        {t('addAddress')}
      </Button>
    </form>
  );
}

export function MissingAddresses(): ReactElement | null {
  const t = useTranslations('compose');
  const recipients = useComposeStore((s) => s.recipients);
  const preferred = useComposeStore((s) => s.schemePreference);
  const lacking = recipients.filter((recipient) => addressOf(recipient, preferred) === null);
  if (lacking.length === 0) return null;
  const records = groupByKem(recipients, preferred).length;
  return (
    <section
      className="flex flex-col gap-3 rounded-lg border border-border bg-background p-3"
      data-testid="compose-missing-addresses"
      data-records={records}
    >
      <div className="flex flex-col gap-0.5">
        <h3 className="text-sm font-medium text-foreground">
          {records > 1 ? t('separateTitle') : t('otherSchemeTitle', { kem: preferred })}
        </h3>
        <p className="text-xs text-muted-foreground">
          {records > 1
            ? t('separateBody', { kem: preferred })
            : t('otherSchemeBody', { kem: preferred })}
        </p>
      </div>
      {lacking.map((recipient) => (
        <MissingAddress key={recipient.id} recipient={recipient} kem={preferred} />
      ))}
    </section>
  );
}
