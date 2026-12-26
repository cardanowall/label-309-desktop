// Whether the user has made sure that a key is that of the contact whose name is shown.
// Without that the name is no more than what they call whoever has the key.

import { ShieldCheck, ShieldQuestionMark } from 'lucide-react';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { cn } from '../lib/cn';

export function ContactMark({ isChecked }: { readonly isChecked: boolean }): ReactElement {
  const t = useTranslations('contacts');
  const text = t(isChecked ? 'markChecked' : 'markNotChecked');
  const Icon = isChecked ? ShieldCheck : ShieldQuestionMark;
  return (
    <span
      role="img"
      aria-label={text}
      title={text}
      data-testid="contact-mark"
      data-checked={isChecked ? 'true' : 'false'}
      className={cn(
        'inline-flex shrink-0',
        isChecked ? 'text-success-text' : 'text-muted-foreground',
      )}
    >
      <Icon size={14} aria-hidden="true" />
    </span>
  );
}
