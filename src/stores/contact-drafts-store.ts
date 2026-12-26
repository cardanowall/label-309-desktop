// What was typed into the forms of the contacts and is not saved yet, so it is still there
// when the user comes back from another contact or another screen.

import { create } from 'zustand';

import type { ContactFields } from '../lib/contact-fields';

// The place of the form for a contact that is not there yet, beside those of the contacts,
// which go by their signing key.
export const NEW_CONTACT = 'new';

interface ContactDraftsState {
  drafts: Readonly<Record<string, ContactFields>>;
  // Keep what is typed, or forget it.
  keep: (key: string, fields: ContactFields | null) => void;
}

export const useContactDraftsStore = create<ContactDraftsState>((set) => ({
  drafts: {},
  keep: (key, fields) =>
    set(({ drafts: { [key]: _, ...others } }) => ({
      drafts: fields === null ? others : { ...others, [key]: fields },
    })),
}));
