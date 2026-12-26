// What few records need: a Merkle batch, and the record this one takes the place of.

import { useId, useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { txHashIn } from '../../lib/tx-hash';
import { useComposeStore } from '../../stores/compose-store';
import { Disclosure } from '../ui/disclosure';
import { Input } from '../ui/input';
import { MerkleSection } from './merkle-section';

function Supersedes(): ReactElement {
  const t = useTranslations('compose');
  const tx = useComposeStore((s) => s.supersedesTx);
  const setTx = useComposeStore((s) => s.setSupersedesTx);
  const sign = useComposeStore((s) => s.sign);
  const hintId = useId();
  const isEmpty = tx.trim().length === 0;
  const isInvalid = !isEmpty && txHashIn(tx) === null;
  return (
    <div className="flex flex-col gap-1.5 text-sm">
      <label className="flex flex-col gap-1.5">
        <span className="text-foreground">{t('supersedesLabel')}</span>
        <Input
          type="text"
          autoComplete="off"
          spellCheck={false}
          value={tx}
          onChange={(event) => setTx(event.target.value)}
          placeholder={t('supersedesPlaceholder')}
          aria-invalid={isInvalid}
          aria-describedby={hintId}
          data-testid="compose-supersedes"
          className="font-mono text-xs"
        />
      </label>
      <div id={hintId} className="text-xs">
        {isInvalid ? (
          <p
            role="alert"
            data-testid="compose-supersedes-invalid"
            className="text-destructive-text"
          >
            {t('supersedesInvalid')}
          </p>
        ) : !isEmpty && !sign ? (
          // Without a signature nobody can tell that both are of the same author.
          <p
            role="status"
            data-testid="compose-supersede-unsigned-hint"
            className="text-warning-text"
          >
            {t('supersedeUnsignedHint')}
          </p>
        ) : null}
      </div>
    </div>
  );
}

export function MoreOptions(): ReactElement {
  const t = useTranslations('compose');
  // Not folded away when there is something in it from the start.
  const [isInUse] = useState(() => {
    const { merkleEnabled, supersedesTx } = useComposeStore.getState();
    return merkleEnabled || supersedesTx.trim().length > 0;
  });
  return (
    <Disclosure label={t('moreOptions')} testId="compose-more" startsOpen={isInUse}>
      <MerkleSection />
      <Supersedes />
    </Disclosure>
  );
}
