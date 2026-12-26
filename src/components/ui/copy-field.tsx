// A reusable copy affordance for the long, load-bearing public values the detail
// panes surface — transaction hashes, signer keys, signature pubkeys, content
// digests, storage URIs, nonces.
//
// Two exports share one clipboard core:
//   - `CopyButton` — the bare icon button (Copy ⇄ Check), the affordance the
//     identity-key blocks already used; extracted here so every surface copies
//     the same way. It copies the FULL value and flips to a transient "copied"
//     state, or the app says that it could not be copied. The `${testId}-copy` suffix is applied here, so a
//     caller passes the field's base testId.
//   - `CopyField` — a labelled row: a small field label, the value rendered as
//     middle-truncated monospace (so a 64-hex hash or a ~2000-char post-quantum
//     key never blows out the column), and the copy button. The copy always puts
//     the WHOLE value on the clipboard regardless of how it is truncated on
//     screen, and the untruncated value rides in a `title` for hover/inspection.
//
// EVERY value these expose is a PUBLIC record reference (a tx hash, a public key,
// a digest, a URI, a nonce) — never secret bytes — so putting it on the clipboard
// is safe. Tests assert the rendered semantics (the copy button's aria-label /
// data-copied state, the field's value text), never a CSS token.

import { Check, Copy } from 'lucide-react';
import { useEffect, useState, type ReactElement, type ReactNode } from 'react';
import { useTranslations } from 'use-intl';

import { Button } from './button';
import { useCopy } from '../../hooks/use-copy';
import { cn } from '../../lib/cn';

// A window event a successful copy fires so the single shared live region can
// announce it. Using an event (rather than a per-button live region) keeps the
// announcement mechanism centralized: one polite region for the whole app instead
// of one per copy affordance, which would announce from wherever focus happens to
// be.
const COPIED_EVENT = 'cw:copied';

// Signal a successful copy to the shared announcer. Fire-and-forget: with no
// announcer mounted (e.g. an isolated component test) it is a harmless no-op.
function announceCopied(): void {
  if (typeof window === 'undefined') return;
  window.dispatchEvent(new CustomEvent(COPIED_EVENT));
}

// The single polite live region for copy confirmations, mounted once in the app
// shell. On each successful copy it clears then re-sets the localized "Copied"
// text on a short delay, so even repeated identical copies produce a fresh DOM
// change that assistive tech re-announces (an unchanged aria-live value is silent).
export function CopyAnnouncer(): ReactElement {
  const t = useTranslations('chrome');
  const [message, setMessage] = useState('');
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const onCopied = (): void => {
      setMessage('');
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => setMessage(t('copied')), 30);
    };
    window.addEventListener(COPIED_EVENT, onCopied);
    return () => {
      window.removeEventListener(COPIED_EVENT, onCopied);
      if (timer) clearTimeout(timer);
    };
  }, [t]);
  return (
    <div role="status" aria-live="polite" className="sr-only" data-testid="copy-announcer">
      {message}
    </div>
  );
}

// The number of leading / trailing characters kept when a value is too long to
// show whole. A 64-hex hash shows as `0123456789…cdef`; the full value is always
// what gets copied and what rides in the `title`.
const TRUNCATE_HEAD = 10;
const TRUNCATE_TAIL = 6;
// Below this length a value is shown in full (truncating it would save nothing).
const TRUNCATE_THRESHOLD = TRUNCATE_HEAD + TRUNCATE_TAIL + 1;

// Middle-truncate a value to `head…tail`, or return it unchanged when short. A
// blank value renders as an em dash so an absent field reads as "none", not empty.
function middleTruncate(value: string): string {
  if (value.length === 0) {
    return '—';
  }
  if (value.length <= TRUNCATE_THRESHOLD) {
    return value;
  }
  return `${value.slice(0, TRUNCATE_HEAD)}…${value.slice(-TRUNCATE_TAIL)}`;
}

export interface CopyButtonProps {
  // The full value placed on the clipboard. Always a public reference, never
  // secret bytes.
  readonly value: string;
  // The accessible label for the button (e.g. "Copy transaction hash").
  readonly label: string;
  // The field's base test id; the rendered button is `${testId}-copy`.
  readonly testId: string;
}

// A bare icon copy button that reflects a transient copied state.
export function CopyButton({ value, label, testId }: CopyButtonProps): ReactElement {
  const { isCopied: copied, copy } = useCopy({ onCopied: announceCopied });

  return (
    <Button
      type="button"
      variant="ghost"
      size="icon-sm"
      onClick={() => copy(value)}
      aria-label={label}
      data-testid={`${testId}-copy`}
      data-copied={copied ? 'true' : 'false'}
      className="shrink-0"
    >
      {copied ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
    </Button>
  );
}

export interface CopyFieldProps {
  // The field's label (e.g. "tx", "signer", "nonce").
  readonly label: string;
  // The full value. Shown middle-truncated when long; copied in full.
  readonly value: string;
  // The field's base test id; the value is `testId` and the copy button is
  // `${testId}-copy`.
  readonly testId: string;
  // The copy button's accessible label; defaults to the localized "Copy {label}".
  readonly copyLabel?: string;
  // An optional hover hint on the LABEL (e.g. expanding a demoted wire acronym).
  // Never the only place a needed value lives — the value stays statically
  // visible; the hint only enriches the human label.
  readonly labelHint?: string;
  // Optional extra classes on the row.
  readonly className?: string;
  // What else can be done with the value, after the copy button.
  readonly children?: ReactNode;
}

// A labelled, copyable value row: the label, the middle-truncated monospace
// value, and a copy button. The whole untruncated value is copied and rides in a
// `title` for inspection. Used for every hash / key / signature / tx / URI /
// nonce in the detail panes, so they all copy and truncate consistently.
export function CopyField({
  label,
  value,
  testId,
  copyLabel,
  labelHint,
  className,
  children,
}: CopyFieldProps): ReactElement {
  const t = useTranslations('chrome');
  const display = middleTruncate(value);
  // The copy button's accessible name. An explicit `copyLabel` always wins; the
  // default is the localized "Copy {label}" so a caller that omits it never
  // ships an English literal in a non-English locale. An empty `label` still
  // yields a non-empty, localized name, so the button is always named.
  const copyAriaLabel = copyLabel ?? t('copyValue', { label });
  return (
    <div className={cn('flex items-center gap-2', className)} data-testid={`${testId}-field`}>
      <span
        className="w-24 shrink-0 break-words hyphens-auto text-xs text-muted-foreground"
        title={labelHint}
      >
        {label}
      </span>
      <code
        data-testid={testId}
        title={value.length > 0 ? value : undefined}
        className="min-w-0 truncate font-mono text-xs text-foreground"
      >
        {display}
      </code>
      <CopyButton value={value} label={copyAriaLabel} testId={testId} />
      {children}
    </div>
  );
}
