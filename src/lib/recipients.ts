// Whom a record is sealed to, and with which encryption.
//
// A record has one key encapsulation scheme for all its recipients, and an address belongs
// to one scheme. So recipients whom no one scheme serves get a record each: those who have
// an address of the scheme the user prefers are in the one, the others are in the other.
//
// The kind of an address is told by its prefix, as the core tells it. Whether the address is
// a real one only the core knows.

export type Kem = 'x25519' | 'mlkem768x25519';

// The prefixes with the character that ends them. The rest of a classical address may begin
// with any letters, also with those of the other prefix.
const PQC_PREFIX = 'age1pqc1';
const CLASSICAL_PREFIX = 'age1';

// The one form of an address, which may be written in capitals as well. Whatever is
// compared or kept is in it.
export function canonicalAddress(address: string): string {
  return address.trim().toLowerCase();
}

// The scheme an address belongs to, or null when it does not look like an address.
export function classifyRecipient(address: string): Kem | null {
  const canonical = canonicalAddress(address);
  if (canonical.startsWith(PQC_PREFIX)) return 'mlkem768x25519';
  return canonical.startsWith(CLASSICAL_PREFIX) ? 'x25519' : null;
}

// Whether anything can be sealed to a contact.
export function hasAddress(contact: {
  readonly x25519_recipient: string | null;
  readonly xwing_recipient: string | null;
}): boolean {
  return contact.x25519_recipient !== null || contact.xwing_recipient !== null;
}

export function looksLikeRecipient(address: string): boolean {
  return classifyRecipient(address) !== null;
}

// One person, by whichever addresses are known: at least one.
export interface RecipientEntry {
  // Of the row in the form, not of the person.
  readonly id: string;
  readonly classical: string | null;
  readonly pqc: string | null;
  // Of which schemes the user added an address for this record, because the contact has none.
  readonly added: readonly Kem[];
  // The name and the signing key of the contact they were taken from.
  readonly label?: string;
  readonly ed25519Pub?: string;
}

// What a contact says about who they are and where they receive.
type Addressee = Readonly<{
  label: string;
  ed25519_pub: string;
  x25519_recipient: string | null;
  xwing_recipient: string | null;
}>;

// The recipient as the address book has them now. An address it does not have stays only if
// the user added it for this record: any other the contact has no more. What is the same
// stays the same object.
export function asInTheBook(recipient: RecipientEntry, contact: Addressee): RecipientEntry {
  const inTheBook = { x25519: contact.x25519_recipient, mlkem768x25519: contact.xwing_recipient };
  const added = recipient.added.filter((kem) => inTheBook[kem] === null);
  const now = (kem: Kem): string | null => {
    const address = inTheBook[kem];
    if (address !== null) return canonicalAddress(address);
    return added.includes(kem) ? addressOf(recipient, kem) : null;
  };
  const { label } = contact;
  const current = {
    ...recipient,
    classical: now('x25519'),
    pqc: now('mlkem768x25519'),
    added,
    label,
  };
  const isSame =
    hasSameAddresses(current, recipient) &&
    added.length === recipient.added.length &&
    label === recipient.label;
  return isSame ? recipient : current;
}

export function hasSameAddresses(one: RecipientEntry, other: RecipientEntry): boolean {
  return one.classical === other.classical && one.pqc === other.pqc;
}

export function addressOf(recipient: RecipientEntry, kem: Kem): string | null {
  return kem === 'mlkem768x25519' ? recipient.pqc : recipient.classical;
}

// The recipients of one record, by their addresses of its scheme. Two recipients can have
// one address, and that is in it once.
export interface KemGroup {
  readonly kem: Kem;
  readonly recipients: readonly string[];
}

// Who is left when nobody is there twice: an address that was pasted and is one of a contact
// here by now would cost another record for the same person.
function withoutPastedTwins(recipients: readonly RecipientEntry[]): readonly RecipientEntry[] {
  const known = new Set(
    recipients.flatMap(({ ed25519Pub, classical, pqc }) =>
      ed25519Pub === undefined ? [] : [classical, pqc],
    ),
  );
  const isKnown = (address: string | null): boolean => address === null || known.has(address);
  return recipients.filter(
    ({ ed25519Pub, classical, pqc }) =>
      ed25519Pub !== undefined || !(isKnown(classical) && isKnown(pqc)),
  );
}

// A group for each record that is needed, none of them empty, the post-quantum one first.
export function groupByKem(all: readonly RecipientEntry[], preferred: Kem): KemGroup[] {
  const recipients = withoutPastedTwins(all);
  const kemOf = (recipient: RecipientEntry): Kem => {
    if (addressOf(recipient, preferred) !== null) return preferred;
    return preferred === 'x25519' ? 'mlkem768x25519' : 'x25519';
  };
  return (['mlkem768x25519', 'x25519'] as const).flatMap((kem) => {
    const addresses = recipients
      .filter((recipient) => kemOf(recipient) === kem)
      .flatMap((recipient) => addressOf(recipient, kem) ?? []);
    return addresses.length > 0 ? [{ kem, recipients: [...new Set(addresses)] }] : [];
  });
}
