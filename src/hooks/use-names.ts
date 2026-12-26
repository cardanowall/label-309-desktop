// Who a key or an identity is: what the user calls it, wherever it is shown.

import { useEffect, useMemo } from 'react';

import { useIdentities } from './use-identities';
import { useIdentityLabels } from './use-identity-labels';
import { verifiedVia } from '../lib/verified-via';
import { useContactsStore } from '../stores/contacts-store';

export interface IdentityName {
  readonly id: string;
  readonly name: string;
  // Its signing key in hex, from which its picture is drawn.
  readonly key: string;
}

export interface KnownSigner {
  readonly name: string;
  // Whether the user has made sure that a contact has this key. Null for a key of their own.
  readonly isChecked: boolean | null;
}

export interface Names {
  readonly identities: readonly IdentityName[];
  // One of the user's own identities, or null when it is not in the vault any more.
  readonly identity: (id: string | null) => IdentityName | null;
  // Whose signing key this is, or null when it is nobody the user knows.
  readonly signer: (key: string) => KnownSigner | null;
}

export function useNames(): Names {
  const projections = useIdentities();
  const { nameFor } = useIdentityLabels();
  const contacts = useContactsStore((s) => s.contacts);
  const readContacts = useContactsStore((s) => s.refresh);
  useEffect(() => {
    void readContacts();
  }, [readContacts]);

  return useMemo(() => {
    const identities = projections.map((one, index) => ({
      id: one.identity_id,
      name: nameFor(one.identity_id, index),
      key: one.ed25519_pub,
    }));
    const byId = new Map(identities.map((one) => [one.id, one]));
    const byKey = new Map(contacts.map((one) => [one.ed25519_pub, one]));
    const own = new Map(identities.map((one) => [one.key, one.name]));
    return {
      identities,
      identity: (id) => (id === null ? null : (byId.get(id) ?? null)),
      signer: (key) => {
        const mine = own.get(key);
        if (mine !== undefined) return { name: mine, isChecked: null };
        const contact = byKey.get(key);
        return contact === undefined
          ? null
          : { name: contact.label, isChecked: verifiedVia(contact) !== undefined };
      },
    };
  }, [projections, nameFor, contacts]);
}
