// The contacts of the user: who they are called and which keys and addresses they have,
// all of it public, none of it secret.
//
// They change only by what is done here, or when a backup is restored. A change that
// the core has made is shown at once, whether or not the list can be read again after it.
// Of two readings that overlap, the later one counts.

import { create } from 'zustand';

import type {
  ContactAnswer_Serialize,
  ContactDto_Serialize,
  ContactInput_Deserialize,
} from '../bindings';
import { commands } from '../bindings';
import type { CommandResult } from '../lib/ipc';
import { isOk, oneAtATime, settled } from '../lib/ipc';
import { DROPPED, FAILED, READ_AGAIN, type ReadingOutcome } from '../lib/paged-list';

interface ContactsState {
  // By name, in the order of the language of the user.
  contacts: readonly ContactDto_Serialize[];
  // `failed` when the list could not be read; what is shown then is from before.
  phase: 'loading' | 'ready' | 'failed';

  refresh: () => Promise<ReadingOutcome>;
  // Add a contact, unless there is one with this signing key. The core checks the key and
  // the addresses; what is wrong with them is in the answer.
  add: (input: ContactInput_Deserialize) => Promise<CommandResult<ContactAnswer_Serialize>>;
  // Change the contact that has this signing key.
  change: (input: ContactInput_Deserialize) => Promise<CommandResult<ContactAnswer_Serialize>>;
  remove: (ed25519Pub: string) => Promise<CommandResult<null>>;
}

const write = oneAtATime();

const byName = (contacts: readonly ContactDto_Serialize[]): readonly ContactDto_Serialize[] =>
  [...contacts].sort((a, b) => a.label.localeCompare(b.label));

export const useContactsStore = create<ContactsState>((set, get) => {
  let readings = 0;
  // Show a change the core has made. A reading that began before it knows nothing of it.
  const show = (key: string, contact: ContactDto_Serialize | null): void => {
    readings += 1;
    const others = get().contacts.filter((one) => one.ed25519_pub !== key);
    set({ contacts: byName(contact === null ? others : [...others, contact]) });
  };
  const save = async (
    saving: () => Promise<CommandResult<ContactAnswer_Serialize>>,
  ): Promise<CommandResult<ContactAnswer_Serialize>> => {
    const result = await settled(write(saving));
    if (isOk(result) && result.data.kind === 'saved') {
      show(result.data.contact.ed25519_pub, result.data.contact);
      await get().refresh();
    }
    return result;
  };
  return {
    contacts: [],
    phase: 'loading',

    refresh: async () => {
      const reading = (readings += 1);
      const result = await settled(commands.listContacts());
      if (reading !== readings) return DROPPED;
      set(isOk(result) ? { contacts: byName(result.data), phase: 'ready' } : { phase: 'failed' });
      return isOk(result) ? READ_AGAIN : FAILED;
    },

    add: (input) => save(() => commands.addContact(input)),
    change: (input) => save(() => commands.changeContact(input)),

    remove: async (ed25519Pub: string) => {
      const result = await settled(write(() => commands.deleteContact(ed25519Pub)));
      if (isOk(result)) {
        show(ed25519Pub, null);
        await get().refresh();
      }
      return result;
    },
  };
});
