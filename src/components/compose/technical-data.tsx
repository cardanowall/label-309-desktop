// What the record will be on the chain, for who wants to know: the hashes of its files, its
// shape, and how much of what fits into a transaction it takes.

import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { QuoteDto_Serialize } from '../../bindings';
import { MAX_RECORD_BYTES } from '../../lib/compose-limits';
import { formatBytes } from '../../lib/format-bytes';
import { groupByKem, type KemGroup } from '../../lib/recipients';
import { txHashIn } from '../../lib/tx-hash';
import { leafCount, isQuoteTooLarge, useComposeStore } from '../../stores/compose-store';
import { CopyField } from '../ui/copy-field';
import { Disclosure } from '../ui/disclosure';
import { Progress } from '../ui/progress';
import { RecordSchematic } from './record-schematic';

// One reference, so that a selector that has no offer gives the same each time.
const NO_QUOTES: readonly QuoteDto_Serialize[] = [];

// A mixed selection is several records, and the largest is what matters: by its bytes once
// they are known, for a post-quantum slot weighs many classical ones, and by its recipients
// until then.
function largestOf(
  groups: readonly KemGroup[],
  quotes: readonly QuoteDto_Serialize[],
): KemGroup | null {
  const weights = groups.map((group, index) =>
    quotes.length === groups.length ? Number(quotes[index]!.record_bytes) : group.recipients.length,
  );
  return groups[weights.indexOf(Math.max(...weights))] ?? null;
}

function FileHashes(): ReactElement | null {
  const t = useTranslations('compose');
  const tRecord = useTranslations('recordDetail');
  const files = useComposeStore((s) => s.files);
  const read = files.filter(({ status }) => status === 'done');
  if (read.length === 0) return null;
  return (
    <section className="flex flex-col gap-2" data-testid="compose-file-hashes">
      <h4 className="text-xs font-medium text-muted-foreground">{t('fileHashes')}</h4>
      <ul className="flex flex-col gap-3">
        {read.map((file) => (
          <li key={file.id} className="flex flex-col gap-0.5">
            <span className="truncate text-sm text-foreground">{file.name}</span>
            {(
              [
                ['sha2-256', file.sha256Hex],
                ['blake2b-256', file.blake2b256Hex],
              ] as const
            ).map(([alg, digest]) => (
              <CopyField
                key={alg}
                label={alg}
                value={digest ?? ''}
                testId={`compose-file-${file.id}-${alg}`}
                copyLabel={tRecord('copyDigestAria', { alg })}
              />
            ))}
          </li>
        ))}
      </ul>
    </section>
  );
}

function RecordShape(): ReactElement {
  const t = useTranslations('compose');
  const fileCount = useComposeStore((s) => s.files.length);
  const mode = useComposeStore((s) => s.sealMode);
  const isForSelf = useComposeStore((s) => s.sealToSelf);
  const schemePreference = useComposeStore((s) => s.schemePreference);
  const recipients = useComposeStore((s) => s.recipients);
  const signedIdentity = useComposeStore((s) => s.sign);
  const supersedes = useComposeStore((s) => txHashIn(s.supersedesTx));
  const merkleLeafCount = useComposeStore(leafCount);
  const isManifestStored = useComposeStore((s) => s.merkleUploadManifest);
  const quotes = useComposeStore((s) => s.offer?.records ?? NO_QUOTES);

  // Only files are encrypted. Without them the record is a public batch in any mode.
  const isForPeople = mode === 'people' && fileCount > 0;
  const group = isForPeople ? largestOf(groupByKem(recipients, schemePreference), quotes) : null;
  return (
    <section className="flex flex-col gap-2">
      <h4 className="text-xs font-medium text-muted-foreground">{t('recordShape')}</h4>
      <RecordSchematic
        model={{
          itemCount: fileCount,
          itemsUploaded: fileCount > 0 && mode !== 'hashes-only',
          sealed: isForPeople || (mode === 'passphrase' && fileCount > 0),
          kemMode: isForPeople ? (group?.kem ?? schemePreference) : null,
          recipientSlots: isForPeople ? (group?.recipients.length ?? 0) + (isForSelf ? 1 : 0) : 0,
          hasMerkle: merkleLeafCount > 0,
          merkleManifestUploaded: merkleLeafCount > 0 && isManifestStored,
          merkleLeafCount,
          supersedesTx: supersedes,
          signedIdentity,
        }}
      />
    </section>
  );
}

// How large the record is, which only the core can tell, when it asks for the price.
function RecordSize(): ReactElement | null {
  const t = useTranslations('compose');
  const locale = useLocale();
  const quotes = useComposeStore((s) => s.offer?.records ?? NO_QUOTES);
  // One that does not fit gets no price, so its size is not known either.
  const isTooLarge = useComposeStore((s) => isQuoteTooLarge(s.quoteStatus, s.quoteError));
  if (quotes.length === 0 && !isTooLarge) return null;
  const bytes = Math.max(...quotes.map((quote) => Number(quote.record_bytes)));
  const max = formatBytes(String(MAX_RECORD_BYTES), locale);
  return (
    <section className="flex flex-col gap-2" data-testid="compose-record-size">
      <div className="flex items-baseline justify-between gap-2 text-xs">
        <h4 className="font-medium text-muted-foreground">{t('recordSize')}</h4>
        <span className="text-foreground tabular-nums">
          {isTooLarge
            ? t('recordSizeOver', { max })
            : t('recordSizeOf', { size: formatBytes(String(bytes), locale), max })}
        </span>
      </div>
      <Progress
        value={isTooLarge ? 100 : (bytes / MAX_RECORD_BYTES) * 100}
        tone={isTooLarge ? 'danger' : 'normal'}
        aria-label={t('recordSize')}
        data-over-limit={isTooLarge}
      />
    </section>
  );
}

export function TechnicalData(): ReactElement | null {
  const t = useTranslations('recordDetail');
  const isEmpty = useComposeStore((s) => s.files.length === 0 && leafCount(s) === 0);
  if (isEmpty) return null;
  return (
    <Disclosure label={t('technical')} testId="compose-technical">
      <FileHashes />
      <RecordShape />
      <RecordSize />
    </Disclosure>
  );
}
