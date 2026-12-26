// A row of the Explorer: who signed the record, what is in it, and how settled it is.

import { FileLock2, FileText, type LucideIcon } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { RecordSummaryDto_Serialize } from '../../bindings';
import type { Names } from '../../hooks/use-names';
import { formatRowTime } from '../../lib/row-time';
import { ContextActions, type Action } from '../actions';
import { ContactMark } from '../contact-mark';
import { Fingerprint, type FingerprintSize } from '../fingerprint';
import { ListRow } from '../list-row';
import { RecordIcon } from '../record-detail';
import type { RowProps } from '../row-list';
import { DepthState } from '../row-state';

// How much of a key stands for a signer the user has no name for.
const KEY_CHARS = 16;

export interface Signer {
  readonly name: string;
  // Whether the name is one the user knows, and not a part of the key.
  readonly isKnown: boolean;
  // Null for a record that is not signed.
  readonly key: string | null;
  // Whether the user has made sure that a contact has this key. Null for anybody else.
  readonly isChecked: boolean | null;
}

export function useSignerOf(names: Names): (summary: RecordSummaryDto_Serialize) => Signer {
  const t = useTranslations('explorer');
  return ({ signer_ed25519: key }) => {
    if (key === null) return { name: t('unsigned'), isKnown: false, key, isChecked: null };
    const known = names.signer(key);
    return known === null
      ? { name: `${key.slice(0, KEY_CHARS)}…`, isKnown: false, key, isChecked: null }
      : { name: known.name, isKnown: true, key, isChecked: known.isChecked };
  };
}

export function SignerPicture({
  summary,
  size,
}: {
  readonly summary: RecordSummaryDto_Serialize;
  readonly size: FingerprintSize;
}): ReactElement {
  // Whether it is sealed is read off the record itself, not off what the gateway calls it.
  const icon: LucideIcon = summary.has_enc ? FileLock2 : FileText;
  return summary.signer_ed25519 === null ? (
    <RecordIcon icon={icon} />
  ) : (
    <Fingerprint value={summary.signer_ed25519} size={size} decorative />
  );
}

export function ExplorerRow({
  summary,
  props,
  selected,
  names,
  actions,
  now,
}: {
  readonly summary: RecordSummaryDto_Serialize;
  readonly props: RowProps;
  readonly selected: boolean;
  readonly names: Names;
  readonly actions: readonly Action[];
  readonly now: Date;
}): ReactElement {
  const t = useTranslations('explorer');
  const tRecord = useTranslations('recordDetail');
  const locale = useLocale();
  const signer = useSignerOf(names)(summary);
  return (
    <ListRow
      row={props}
      testId={`explorer-row-${summary.tx_hash}`}
      selected={selected}
      picture={<SignerPicture summary={summary} size={28} />}
      title={signer.name}
      mark={signer.isChecked === null ? null : <ContactMark isChecked={signer.isChecked} />}
      isMono={signer.key !== null && !signer.isKnown}
      isMuted={signer.key === null}
      time={formatRowTime(summary.block_time, locale, now)}
      detail={
        <>
          {t(summary.has_enc ? 'sealedBadge' : 'publicBadge')}
          {summary.item_count === 0
            ? null
            : ` · ${tRecord('fileCount', { n: summary.item_count })}`}
        </>
      }
      state={<DepthState confirmations={summary.num_confirmations} />}
      menu={<ContextActions actions={actions} />}
      data={{ 'data-sealed': summary.has_enc ? 'true' : 'false' }}
    />
  );
}
