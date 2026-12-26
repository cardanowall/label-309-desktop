// The form of a contact in a dialog, for the screens where the user comes upon a key or an
// address of somebody.

import { useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import type { ContactDto_Serialize } from '../bindings';
import { contactFields, type ContactPrefill } from '../lib/contact-fields';
import { ContactForm } from './contact-form';
import { Dialog, DialogContent, DialogTitle } from './ui/dialog';

interface ContactDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  // The contact that is changed, or null to add one.
  readonly existing?: ContactDto_Serialize | null;
  readonly intro?: string | undefined;
  readonly prefill?: ContactPrefill | undefined;
  // Who closes the dialog leaves everything as it was: nobody has to save a contact.
  readonly onSaved: (contact: ContactDto_Serialize) => void;
}

function DialogForm({
  onOpenChange,
  existing: asked = null,
  intro,
  prefill,
  onSaved,
}: ContactDialogProps): ReactElement {
  const t = useTranslations('contacts');
  const [existing, setExisting] = useState(asked);
  const [fields, setFields] = useState(() => contactFields(asked, prefill));
  return (
    <>
      {/* The form has a heading that is seen. */}
      <DialogTitle className="sr-only">
        {t(existing === null ? 'dialogAddTitle' : 'dialogEditTitle')}
      </DialogTitle>
      <ContactForm
        key={existing?.ed25519_pub ?? ''}
        existing={existing}
        fields={fields}
        onFields={setFields}
        intro={existing === asked ? intro : undefined}
        onSaved={(contact, isShown) => {
          if (!isShown) return;
          onSaved(contact);
          onOpenChange(false);
        }}
        onExisting={(contact) => {
          setExisting(contact);
          setFields(contactFields(contact, fields));
        }}
        onCancel={() => onOpenChange(false)}
      />
    </>
  );
}

export function ContactDialog(props: ContactDialogProps): ReactElement {
  const t = useTranslations('contacts');
  return (
    <Dialog open={props.open} onOpenChange={props.onOpenChange}>
      <DialogContent
        closeLabel={t('dialogClose')}
        aria-describedby={undefined}
        className="p-0"
        data-testid="contact-dialog"
      >
        <DialogForm {...props} />
      </DialogContent>
    </Dialog>
  );
}
