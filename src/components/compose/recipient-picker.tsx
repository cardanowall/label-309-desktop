// The recipient picker for "encrypt for people": a contacts-backed WAI-ARIA
// combobox whose input doubles as the raw-address paste fallback, the entered
// recipient rows (contact label + fingerprint avatar, or the truncated raw
// address), and the "Save to contacts" upgrade path for unlabeled entries.
//
// At-input guidance: a contact lacking the preferred scheme's address is
// flagged IN the suggestion row (scheme-only chip + the split/switch
// consequence), and a pasted address of the non-preferred scheme shows the
// same consequence under the input — both BEFORE anything is added. The
// KemResolutionPanel stays the post-hoc resolver for a mixed set.
//
// Self-address fold: an address that belongs to the ACTIVE publishing identity
// never becomes a recipient row — it folds into "Keep a copy I can open"
// (sealToSelf) with an inline note, because a self copy is the same wrap slot
// that entry would have produced.
//
// Self-contained — reads the compose/contacts/active-identity stores and the
// shared identities query directly, no props.

import { X } from 'lucide-react';
import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { ContactDto_Serialize } from '../../bindings';
import { useIdentities } from '../../hooks/use-identities';
import { cn } from '../../lib/cn';
import {
  canonicalAddress,
  classifyRecipient,
  hasAddress,
  type RecipientEntry,
} from '../../lib/recipients';
import { activeIdentityOf, useActiveIdentityStore } from '../../stores/active-identity-store';
import { isDuplicateRecipient, useComposeStore } from '../../stores/compose-store';
import { useContactsStore } from '../../stores/contacts-store';
import { ContactDialog } from '../contact-dialog';
import { KeepsFocus } from '../keeps-focus';
import { Fingerprint } from '../fingerprint';
import { Button } from '../ui/button';
import { Input } from '../ui/input';
import { SchemeChip } from './scheme-chip';

const LISTBOX_ID = 'compose-recipient-listbox';

// The flat option list behind the combobox: the pinned raw-paste row (when the
// input classifies as an age recipient) followed by the matching contacts.
type PickerOption =
  | { readonly kind: 'paste'; readonly address: string }
  | { readonly kind: 'contact'; readonly contact: ContactDto_Serialize };

function optionId(option: PickerOption): string {
  return option.kind === 'paste'
    ? 'compose-recipient-option-paste'
    : `compose-recipient-option-${option.contact.ed25519_pub}`;
}

function ownsAddress(contact: ContactDto_Serialize, address: string): boolean {
  return contact.x25519_recipient === address || contact.xwing_recipient === address;
}

// The name of the one contact who has the address of `entry`. Of several who have it in
// common nothing says which one is meant.
function ownerOf(contacts: readonly ContactDto_Serialize[], entry: RecipientEntry): string | null {
  const address = entry.pqc ?? entry.classical;
  if (address === null) return null;
  const [owner, ...others] = contacts.filter((contact) => ownsAddress(contact, address));
  return owner !== undefined && others.length === 0 ? owner.label : null;
}

// One entered recipient row: contact form (avatar + label) when the entry
// carries address-book metadata, raw truncated address otherwise — the latter
// with the quiet "Save to contacts" affordance.
function RecipientRow({
  entry,
  owner,
  onRemove,
  onSaveContact,
}: {
  readonly entry: RecipientEntry;
  // Whose address it is, of one that was pasted.
  readonly owner: string | null;
  readonly onRemove: () => void;
  readonly onSaveContact: () => void;
}): ReactElement {
  const t = useTranslations('compose');
  const address = entry.pqc ?? entry.classical ?? '';
  return (
    <li
      data-testid="compose-recipient-row"
      className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-3 py-1.5"
    >
      <div className="flex min-w-0 items-center gap-2">
        {entry.ed25519Pub !== undefined ? (
          <Fingerprint value={entry.ed25519Pub} size={24} className="shrink-0" decorative />
        ) : null}
        {entry.label !== undefined ? (
          <span
            className="truncate text-sm font-medium text-foreground"
            data-testid="compose-recipient-label"
          >
            {entry.label}
          </span>
        ) : (
          <span className="flex min-w-0 flex-col">
            {owner === null ? null : (
              <span
                className="truncate text-sm text-foreground"
                data-testid="compose-recipient-owner"
              >
                {owner}
              </span>
            )}
            <span className="truncate font-mono text-xs text-foreground">
              {address.slice(0, 24)}…
            </span>
          </span>
        )}
        {entry.pqc !== null ? <SchemeChip kem="mlkem768x25519" /> : null}
        {entry.classical !== null ? <SchemeChip kem="x25519" /> : null}
      </div>
      <div className="flex shrink-0 items-center gap-1">
        {entry.label === undefined && owner === null ? (
          <Button
            variant="ghost"
            size="sm"
            onClick={onSaveContact}
            data-testid="compose-recipient-save-contact"
          >
            {t('recipientSaveContact')}
          </Button>
        ) : null}
        <Button
          variant="ghost"
          size="icon-sm"
          onClick={onRemove}
          aria-label={t('recipientRemove')}
          data-testid="compose-recipient-remove"
        >
          <X size={14} aria-hidden="true" />
        </Button>
      </div>
    </li>
  );
}

export function RecipientsPicker(): ReactElement {
  const t = useTranslations('compose');
  const tContacts = useTranslations('contacts');

  const recipients = useComposeStore((s) => s.recipients);
  const addRecipient = useComposeStore((s) => s.addRecipient);
  const addContactRecipient = useComposeStore((s) => s.addContactRecipient);
  const upgradeRecipientToContact = useComposeStore((s) => s.upgradeRecipientToContact);
  const removeRecipient = useComposeStore((s) => s.removeRecipient);
  const setSealToSelf = useComposeStore((s) => s.setSealToSelf);

  const contacts = useContactsStore((s) => s.contacts);
  const readContacts = useContactsStore((s) => s.refresh);
  useEffect(() => {
    void readContacts();
  }, [readContacts]);

  // The self-address fold below compares against the receive addresses of the identity that
  // publishes.
  const identities = useIdentities();
  const activeIdentityId = useActiveIdentityStore((s) => s.activeIdentityId);
  const activeIdentity = activeIdentityOf(identities, activeIdentityId);

  // The picker's root container: the blur guard below checks whether focus
  // moved inside it (rows/buttons) versus actually leaving the picker.
  const rootRef = useRef<HTMLDivElement>(null);

  const [draft, setDraft] = useState('');
  const [open, setOpen] = useState(false);
  const [activeIndex, setActiveIndex] = useState(-1);
  // The self-address fold note, shown until the next input change.
  const [folded, setFolded] = useState(false);
  // The unlabeled entry a "Save to contacts" dialog is open for.
  const [saveTarget, setSaveTarget] = useState<RecipientEntry | null>(null);

  const trimmed = draft.trim();
  const pasteKem = classifyRecipient(trimmed);

  const isOwnAddress = (address: string): boolean =>
    activeIdentity !== null &&
    (address === activeIdentity.age_recipient || address === activeIdentity.age1pqc_recipient);

  // Contacts that can receive sealed proofs, are not already entered, and match
  // the query (label substring or fingerprint prefix). An empty query suggests
  // the whole book — the picker is contacts-first.
  const suggestions = useMemo(() => {
    const q = trimmed.toLowerCase();
    return contacts.filter((c) => {
      if (!hasAddress(c)) {
        return false;
      }
      const entry = {
        classical: c.x25519_recipient,
        pqc: c.xwing_recipient,
        ed25519Pub: c.ed25519_pub,
      };
      if (isDuplicateRecipient(recipients, entry)) {
        return false;
      }
      if (q.length === 0) {
        return true;
      }
      // Of a pasted address, whose it is.
      if (pasteKem !== null) return ownsAddress(c, canonicalAddress(trimmed));
      return c.label.toLowerCase().includes(q) || c.fingerprint.startsWith(q);
    });
  }, [contacts, recipients, trimmed, pasteKem]);

  const options = useMemo<PickerOption[]>(() => {
    const pasted: PickerOption[] =
      pasteKem !== null ? [{ kind: 'paste', address: canonicalAddress(trimmed) }] : [];
    return [
      ...pasted,
      ...suggestions.map((contact): PickerOption => ({ kind: 'contact', contact })),
    ];
  }, [pasteKem, trimmed, suggestions]);

  const closePopup = (): void => {
    setOpen(false);
    setActiveIndex(-1);
  };

  const fold = (): void => {
    setSealToSelf(true);
    setFolded(true);
    setDraft('');
    closePopup();
  };

  const commitPaste = (pasted: string): void => {
    if (classifyRecipient(pasted) === null) {
      return;
    }
    const address = canonicalAddress(pasted);
    if (isOwnAddress(address)) {
      fold();
      return;
    }
    // That address and no other, also when it is one of a contact who has two: whoever gave
    // it may have only the key of this one.
    addRecipient(address);
    setDraft('');
    closePopup();
  };

  const commitContact = (contact: ContactDto_Serialize): void => {
    if (
      (contact.x25519_recipient !== null && isOwnAddress(contact.x25519_recipient)) ||
      (contact.xwing_recipient !== null && isOwnAddress(contact.xwing_recipient))
    ) {
      fold();
      return;
    }
    addContactRecipient(contact);
    setDraft('');
    closePopup();
  };

  const commitOption = (option: PickerOption): void => {
    if (option.kind === 'paste') {
      commitPaste(option.address);
    } else {
      commitContact(option.contact);
    }
  };

  // The arrows can choose one that is out of sight.
  const active = open ? options[activeIndex] : undefined;
  const activeId = active === undefined ? undefined : optionId(active);
  useEffect(() => {
    if (activeId !== undefined) {
      document.getElementById(activeId)?.scrollIntoView({ block: 'nearest' });
    }
  }, [activeId]);

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>): void => {
    // The keys belong to the input method while a name is composed with it.
    if (e.nativeEvent.isComposing) return;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setOpen(true);
      setActiveIndex((i) => Math.min(i + 1, options.length - 1));
      return;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActiveIndex((i) => Math.max(i - 1, 0));
      return;
    }
    if (e.key === 'Escape') {
      closePopup();
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      if (active !== undefined) {
        commitOption(active);
      } else if (pasteKem !== null) {
        commitPaste(trimmed);
      }
    }
  };

  return (
    <div ref={rootRef} className="flex flex-col gap-3">
      <span className="text-sm text-foreground">{t('recipientsLabel')}</span>
      <KeepsFocus className="flex flex-col gap-3">
        {recipients.length > 0 ? (
          <ul className="flex flex-col gap-1" data-testid="compose-recipients-list">
            {recipients.map((r) => (
              <RecipientRow
                key={r.id}
                entry={r}
                owner={ownerOf(contacts, r)}
                onRemove={() => removeRecipient(r.id)}
                onSaveContact={() => setSaveTarget(r)}
              />
            ))}
          </ul>
        ) : null}

        <div className="relative flex flex-col gap-1">
          <Input
            type="text"
            role="combobox"
            autoComplete="off"
            spellCheck={false}
            value={draft}
            onChange={(e) => {
              setDraft(e.target.value);
              setOpen(true);
              setActiveIndex(-1);
              setFolded(false);
            }}
            onFocus={() => setOpen(true)}
            onBlur={(e) => {
              // Option clicks keep focus (the listbox prevents mousedown
              // default). Focus moving to the picker's OWN rows/buttons (remove,
              // save-to-contacts) is not a leave either — committing there would
              // silently add unconfirmed text, so only close the popup. A real
              // leave commits a valid pasted address.
              if (
                rootRef.current !== null &&
                e.relatedTarget instanceof Node &&
                rootRef.current.contains(e.relatedTarget)
              ) {
                closePopup();
                return;
              }
              if (pasteKem !== null) {
                commitPaste(trimmed);
              } else {
                closePopup();
              }
            }}
            onKeyDown={onKeyDown}
            placeholder={t('recipientsPlaceholder')}
            aria-label={t('recipientsLabel')}
            aria-expanded={open}
            aria-controls={LISTBOX_ID}
            aria-autocomplete="list"
            aria-activedescendant={activeId}
            data-testid="compose-recipient-input"
          />

          {open ? (
            <ul
              role="listbox"
              id={LISTBOX_ID}
              aria-label={t('recipientsLabel')}
              data-testid="compose-recipient-listbox"
              // Keep focus on the input while clicking an option, so the blur
              // handler never races the click.
              onMouseDown={(e) => e.preventDefault()}
              className="absolute top-full z-10 mt-1 flex max-h-64 w-full flex-col overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-md"
            >
              {options.map((option, index) => {
                const isActive = index === activeIndex;
                if (option.kind === 'paste') {
                  return (
                    <li
                      key="paste"
                      role="option"
                      id={optionId(option)}
                      aria-selected={isActive}
                      onClick={() => commitOption(option)}
                      data-testid="compose-recipient-use-pasted"
                      className={cn(
                        'cursor-pointer truncate rounded-sm px-2 py-1.5 font-mono text-xs text-foreground',
                        isActive ? 'bg-muted' : 'hover:bg-muted/60',
                      )}
                    >
                      {t('recipientUsePasted', { addr: option.address })}
                    </li>
                  );
                }
                const { contact } = option;
                return (
                  <li
                    key={contact.ed25519_pub}
                    role="option"
                    id={optionId(option)}
                    aria-selected={isActive}
                    onClick={() => commitOption(option)}
                    data-testid={`compose-recipient-option-${contact.ed25519_pub}`}
                    className={cn(
                      'flex cursor-pointer flex-col gap-1 rounded-sm px-2 py-1.5',
                      isActive ? 'bg-muted' : 'hover:bg-muted/60',
                    )}
                  >
                    <span className="flex min-w-0 items-center gap-2">
                      <Fingerprint
                        value={contact.fingerprint}
                        size={20}
                        className="shrink-0"
                        decorative
                      />
                      <span className="truncate text-sm font-medium text-foreground">
                        {contact.label}
                      </span>
                      {contact.xwing_recipient !== null ? (
                        <SchemeChip kem="mlkem768x25519" />
                      ) : null}
                      {contact.x25519_recipient !== null ? <SchemeChip kem="x25519" /> : null}
                    </span>
                  </li>
                );
              })}
              {options.length === 0 ? (
                <li
                  aria-disabled="true"
                  data-testid="compose-recipient-no-matches"
                  className="px-2 py-1.5 text-xs text-muted-foreground"
                >
                  {t('recipientPickerNoMatches')}
                </li>
              ) : null}
            </ul>
          ) : null}
        </div>
      </KeepsFocus>

      {folded ? (
        <p
          role="status"
          data-testid="compose-recipient-self-folded"
          className="text-xs text-muted-foreground"
        >
          {t('selfAddressFolded')}
        </p>
      ) : null}

      <ContactDialog
        open={saveTarget !== null}
        onOpenChange={(dialogOpen) => {
          // A dismiss saves nothing: the recipient stays exactly as entered —
          // saving to contacts is optional and never blocks the send.
          if (!dialogOpen) {
            setSaveTarget(null);
          }
        }}
        intro={tContacts('composerSigningKeyIntro')}
        prefill={
          saveTarget !== null
            ? {
                classical: saveTarget.classical ?? undefined,
                pqc: saveTarget.pqc ?? undefined,
              }
            : undefined
        }
        onSaved={(contact) => {
          if (saveTarget !== null) {
            upgradeRecipientToContact(saveTarget.id, contact);
          }
          setSaveTarget(null);
        }}
      />
    </div>
  );
}
