// How the user made sure that the key of a contact is theirs.

import type { ContactDto_Serialize } from '../bindings';

const KEYS = {
  manual: 'verifiedViaManual',
  in_person: 'verifiedViaInPerson',
  qr_handoff: 'verifiedViaQrHandoff',
} as const;

// The key of the text in the `contacts` namespace, or undefined when they have not.
export function verifiedVia({
  verified_via,
}: Pick<ContactDto_Serialize, 'verified_via'>): (typeof KEYS)[keyof typeof KEYS] | undefined {
  return KEYS[verified_via as keyof typeof KEYS];
}
