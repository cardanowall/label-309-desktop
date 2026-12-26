// What is typed into the form of a contact, before it is saved.

import type { ContactDto_Serialize, ContactField, ContactInput_Deserialize } from '../bindings';

// How the user made sure of a contact, as the core knows it, and `none` when they have not.
export const CHECKS = ['none', 'manual', 'in_person', 'qr_handoff'] as const;
export type Check = (typeof CHECKS)[number];

// A check, and the key and the addresses it was made of. It says nothing of others.
interface MadeCheck {
  readonly how: Check;
  readonly key: string;
  readonly addresses: readonly string[];
}

export interface ContactFields {
  readonly label: string;
  readonly signingKey: string;
  readonly classical: string;
  readonly pqc: string;
  // Null until the user chooses it.
  readonly check: MadeCheck | null;
  readonly notes: string;
}

// What is known of a contact before the user types anything.
export type ContactPrefill = Partial<Pick<ContactFields, 'signingKey' | 'classical' | 'pqc'>>;

// What the form begins with. An address that comes from elsewhere is the one that is meant,
// also when the contact has another one.
export function contactFields(
  existing: ContactDto_Serialize | null,
  prefill: ContactPrefill = {},
): ContactFields {
  return {
    label: existing?.label ?? '',
    signingKey: existing?.ed25519_pub ?? prefill.signingKey ?? '',
    classical: prefill.classical || (existing?.x25519_recipient ?? ''),
    pqc: prefill.pqc || (existing?.xwing_recipient ?? ''),
    check: null,
    notes: existing?.notes ?? '',
  };
}

// Whether an address other than the saved one was put in its place, or where there was none.
export function isOtherAddress(typed: string, saved: string | null): boolean {
  return typed.trim() !== '' && typed.trim() !== saved;
}

const canonical = (typed: string): string => typed.trim().toLowerCase();

const addressesIn = ({ classical, pqc }: Pick<ContactFields, 'classical' | 'pqc'>): string[] =>
  [classical, pqc].map(canonical).filter((address) => address !== '');

// The check the user says they have made of what is in the form now.
export function madeNow(how: Check, fields: ContactFields): MadeCheck {
  return { how, key: canonical(fields.signingKey), addresses: addressesIn(fields) };
}

// The last check, whatever is in the form since.
function lastCheck(fields: ContactFields, existing: ContactDto_Serialize | null): MadeCheck | null {
  if (fields.check !== null || existing === null) return fields.check;
  const how = CHECKS.find((one) => one === existing.verified_via) ?? 'none';
  return madeNow(how, contactFields(existing));
}

// Whether the user made sure of what was there before, and has yet to say so of what is
// there now. An address that is there no more changes nothing about the rest.
export function needsNewCheck(
  fields: ContactFields,
  existing: ContactDto_Serialize | null,
): boolean {
  const last = lastCheck(fields, existing);
  if (last === null || last.how === 'none') return false;
  const { key, addresses } = madeNow(last.how, fields);
  return key !== last.key || !addresses.every((address) => last.addresses.includes(address));
}

// How the user made sure of the contact as it is in the form.
export function checkIn(fields: ContactFields, existing: ContactDto_Serialize | null): Check {
  return needsNewCheck(fields, existing) ? 'none' : (lastCheck(fields, existing)?.how ?? 'none');
}

// The fields that cannot be right, as far as their form tells. The core looks at them again.
export function wrongFields(fields: ContactFields): ReadonlySet<ContactField> {
  const wrong = new Set<ContactField>();
  const classical = fields.classical.trim();
  const pqc = fields.pqc.trim();
  if (!/^[0-9a-f]{64}$/i.test(fields.signingKey.trim())) wrong.add('signing_key');
  if (classical !== '' && (!classical.startsWith('age1') || classical.startsWith('age1pqc1'))) {
    wrong.add('classical_address');
  }
  if (pqc !== '' && !pqc.startsWith('age1pqc1')) wrong.add('pq_address');
  return wrong;
}

const orNull = (typed: string): string | null => (typed.trim() === '' ? null : typed.trim());

export function contactInput(
  fields: ContactFields,
  existing: ContactDto_Serialize | null,
): ContactInput_Deserialize {
  const check = checkIn(fields, existing);
  return {
    ed25519_pub: fields.signingKey.trim(),
    label: fields.label.trim(),
    x25519_recipient: orNull(fields.classical),
    xwing_recipient: orNull(fields.pqc),
    verified_via: check === 'none' ? null : check,
    notes: orNull(fields.notes),
  };
}
