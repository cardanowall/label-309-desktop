// What a record says, in Inbox, in Sent and in Explorer alike: its files, which are what
// the user came for, who signed it, and under a fold everything else that is in it.
//
// All of it is public. The verdict on a signature is that of this device, never what the
// gateway says about it, and the number of recipients is only a number: a record does not
// say who they are.

import {
  BadgeCheck,
  Files,
  FileLock2,
  FileQuestionMark,
  FileText,
  Hash,
  KeyRound,
  ShieldAlert,
  ShieldQuestion,
  ShieldX,
  type LucideIcon,
} from 'lucide-react';
import { type ReactElement, type ReactNode } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { DetailSection, PlainField } from './detail';
import { Fingerprint } from './fingerprint';
import { SupersedeGraph } from './supersede-graph';
import { OpenInBrowser } from './tx-ref';
import { Badge } from './ui/badge';
import { CopyField } from './ui/copy-field';
import { Disclosure } from './ui/disclosure';
import type {
  EnvelopeDto_Serialize,
  ItemDetailDto_Serialize,
  MerkleCommitDto,
  RecordDetailDto_Serialize,
  RecordDetailFullDto_Serialize,
  RecordMetaDto_Serialize,
  RecordSignatureDto_Serialize,
} from '../bindings';
import { formatBlockTime } from '../lib/block-time';
import { cn } from '../lib/cn';

// The key exchange that holds against a quantum computer.
const PQ_KEM = 'mlkem768x25519';

// What stands for a record in a list, where there is no one to show.
export function RecordIcon({ icon: Icon }: { readonly icon: LucideIcon }): ReactElement {
  return (
    <span className="flex size-full items-center justify-center rounded-md bg-foreground/6 text-muted-foreground">
      <Icon aria-hidden="true" className="size-[55%]" />
    </span>
  );
}

// ---- Files ----

type FileKind = 'public' | 'sealed' | 'passphrase' | 'unknown' | 'hashOnly';

const FILE_KINDS = {
  public: { icon: FileText, label: 'kindPublic' },
  sealed: { icon: FileLock2, label: 'kindSealed' },
  passphrase: { icon: KeyRound, label: 'kindPassphrase' },
  unknown: { icon: FileQuestionMark, label: 'kindUnknown' },
  hashOnly: { icon: Hash, label: 'kindHashOnly' },
} as const satisfies Record<FileKind, { icon: LucideIcon; label: string }>;

function kindOf(item: ItemDetailDto_Serialize): FileKind {
  if (item.envelope?.opaque === true) return 'unknown';
  if (item.envelope !== null) return item.envelope.has_passphrase ? 'passphrase' : 'sealed';
  return item.uris.length > 0 ? 'public' : 'hashOnly';
}

function Hashes({ item }: { readonly item: ItemDetailDto_Serialize }): ReactElement {
  const t = useTranslations('recordDetail');
  return (
    <>
      {item.hashes.map((hash) => (
        <CopyField
          key={`${hash.alg}-${hash.digest_hex}`}
          label={hash.alg}
          value={hash.digest_hex}
          testId={`record-item-${item.item_idx}-hash-${hash.alg}`}
          copyLabel={t('copyDigestAria', { alg: hash.alg })}
        />
      ))}
    </>
  );
}

function Card({
  icon: Icon,
  title,
  note,
  testId,
  data,
  children,
}: {
  readonly icon: LucideIcon;
  readonly title: string;
  readonly note: string;
  readonly testId: string;
  readonly data?: Readonly<Record<`data-${string}`, string>>;
  readonly children?: ReactNode;
}): ReactElement {
  return (
    <li
      {...data}
      data-testid={testId}
      className="flex flex-col gap-3 rounded-lg border border-border bg-card p-3"
    >
      <div className="flex items-center gap-3">
        <Icon size={20} aria-hidden="true" className="shrink-0 text-muted-foreground" />
        <div className="flex min-w-0 flex-col">
          <span className="text-sm font-medium text-foreground">{title}</span>
          <span className="text-xs text-muted-foreground">{note}</span>
        </div>
      </div>
      {children}
    </li>
  );
}

// The files of the record, each with what can be done with it, and the batches of leaves,
// which are lists of hashes and have no file.
export function RecordFiles({
  record,
  renderAction,
  batchAction,
}: {
  readonly record: RecordDetailFullDto_Serialize;
  readonly renderAction: (item: ItemDetailDto_Serialize) => ReactNode;
  readonly batchAction?: (batch: MerkleCommitDto) => ReactNode;
}): ReactElement {
  const t = useTranslations('recordDetail');
  const { items } = record;
  return (
    <DetailSection heading={t('filesHeading')} testId="record-files">
      <ul className="flex flex-col gap-2">
        {items.map((item) => {
          const kind = kindOf(item);
          return (
            <Card
              key={item.item_idx}
              icon={FILE_KINDS[kind].icon}
              title={items.length === 1 ? t('fileOnly') : t('fileItem', { n: item.item_idx + 1 })}
              note={t(FILE_KINDS[kind].label)}
              testId={`record-item-${item.item_idx}`}
              data={{ 'data-kind': kind }}
            >
              {/* Of such a file the hash is all there is. */}
              {kind === 'hashOnly' ? (
                <div className="flex flex-col gap-1">
                  <Hashes item={item} />
                </div>
              ) : null}
              {renderAction(item)}
            </Card>
          );
        })}
        {record.record.merkle.map((batch) => (
          <Card
            key={batch.root_hex}
            icon={Files}
            title={t('batch')}
            note={t('batchLeaves', { n: Number(batch.leaf_count) })}
            testId="record-batch"
          >
            {batchAction?.(batch)}
          </Card>
        ))}
      </ul>
    </DetailSection>
  );
}

// ---- Signatures ----

// The worst comes first: one bad signature is not made good by others.
const VERDICTS = {
  invalid: { icon: ShieldX, tone: 'text-destructive-text', label: 'sigVerdictInvalid' },
  unsupported: {
    icon: ShieldAlert,
    tone: 'text-muted-foreground',
    label: 'sigVerdictUnsupported',
  },
  unresolved: {
    icon: ShieldQuestion,
    tone: 'text-muted-foreground',
    label: 'sigVerdictUnresolved',
  },
  valid: { icon: BadgeCheck, tone: 'text-success-text', label: 'sigVerdictValid' },
} as const satisfies Record<string, { icon: LucideIcon; tone: string; label: string }>;

type SignatureVerdict = keyof typeof VERDICTS;

function verdictOf(signature: RecordSignatureDto_Serialize): SignatureVerdict {
  return signature.verdict in VERDICTS ? (signature.verdict as SignatureVerdict) : 'invalid';
}

function Verdict({ verdict }: { readonly verdict: SignatureVerdict }): ReactElement {
  const t = useTranslations('recordDetail');
  const { icon: Icon, tone, label } = VERDICTS[verdict];
  return (
    <span className={cn('inline-flex items-center gap-1 font-medium', tone)}>
      <Icon size={14} aria-hidden="true" className="shrink-0" />
      {t(label)}
    </span>
  );
}

// In one word, whether the record is signed and the signatures are good.
export function SignatureVerdictOf({
  signatures,
}: {
  readonly signatures: readonly RecordSignatureDto_Serialize[];
}): ReactElement {
  const t = useTranslations('recordDetail');
  const found = new Set(signatures.map(verdictOf));
  const worst = (Object.keys(VERDICTS) as SignatureVerdict[]).find((one) => found.has(one));
  return (
    <span data-testid="signature-verdict" data-verdict={worst ?? 'unsigned'}>
      {worst === undefined ? t('noSignatures') : <Verdict verdict={worst} />}
    </span>
  );
}

function Signatures({
  signatures,
}: {
  readonly signatures: readonly RecordSignatureDto_Serialize[];
}): ReactElement {
  const t = useTranslations('recordDetail');
  return (
    <DetailSection heading={t('signaturesHeading')} testId="record-signatures">
      {signatures.length === 0 ? (
        <p className="text-xs text-muted-foreground" data-testid="record-signatures-none">
          {t('noSignatures')}
        </p>
      ) : (
        <ul className="flex flex-col gap-3">
          {signatures.map((signature, index) => (
            <li
              key={index}
              data-testid={`record-signature-${index}`}
              data-verdict={signature.verdict}
              className="flex flex-col gap-1"
            >
              <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
                <Verdict verdict={verdictOf(signature)} />
                {signature.signer_type ? (
                  <span>{t('signaturePath', { path: signature.signer_type })}</span>
                ) : null}
                {signature.alg ? <span className="font-mono">{signature.alg}</span> : null}
              </div>
              {signature.signer_ed25519 ? (
                <div className="flex items-center gap-2">
                  <Fingerprint
                    value={signature.signer_ed25519}
                    size={20}
                    className="shrink-0"
                    decorative
                  />
                  <CopyField
                    label={t('signatureField')}
                    value={signature.signer_ed25519}
                    testId={`record-signature-${index}-key`}
                    className="min-w-0 flex-1"
                  />
                </div>
              ) : null}
            </li>
          ))}
        </ul>
      )}
    </DetailSection>
  );
}

// ---- The technical side ----

function Meta({ meta }: { readonly meta: RecordMetaDto_Serialize }): ReactElement {
  const t = useTranslations('recordDetail');
  const locale = useLocale();
  return (
    <DetailSection heading={t('metaHeading')} testId="record-meta">
      <div className="flex flex-col gap-1">
        <CopyField label={t('fieldTx')} value={meta.tx_hash} testId="record-meta-tx">
          <OpenInBrowser txHash={meta.tx_hash} testId="record-meta-tx" />
        </CopyField>
        <CopyField label={t('fieldBlock')} value={meta.block_height} testId="record-meta-block" />
        <PlainField label={t('fieldTime')} testId="record-meta-time">
          {formatBlockTime(meta.block_time, locale)}
        </PlainField>
        <PlainField label={t('fieldConfirmations')} testId="record-meta-confirmations">
          {Number(meta.num_confirmations).toLocaleString(locale)}
        </PlainField>
        {meta.supersedes_tx ? (
          <CopyField
            label={t('fieldSupersedes')}
            value={meta.supersedes_tx}
            testId="record-meta-supersedes"
          />
        ) : null}
        <PlainField label={t('fieldVersion')} testId="record-meta-version">
          {meta.v}
        </PlainField>
        {meta.crit.length > 0 ? (
          <CopyField
            label={t('fieldCrit')}
            value={meta.crit.join(', ')}
            testId="record-meta-crit"
          />
        ) : null}
      </div>
    </DetailSection>
  );
}

function Envelope({
  envelope,
  itemIdx,
}: {
  readonly envelope: EnvelopeDto_Serialize;
  readonly itemIdx: number;
}): ReactElement {
  const t = useTranslations('recordDetail');
  const isPq = envelope.kem === PQ_KEM;
  const slots = Number(envelope.slot_count);
  return (
    <div
      className="flex flex-col gap-1"
      data-testid={`record-item-${itemIdx}-envelope`}
      data-opaque={envelope.opaque ? 'true' : 'false'}
      data-pq={isPq ? 'true' : 'false'}
    >
      <h4 className="flex items-center gap-2 pt-1 text-xs font-medium text-foreground">
        {t('envelopeHeading')}
        {isPq ? (
          <Badge tone="info" data-testid={`record-item-${itemIdx}-pq-badge`}>
            {t('pqBadge')}
          </Badge>
        ) : null}
      </h4>
      {envelope.opaque ? (
        <p className="text-xs text-muted-foreground">{t('envelopeOpaque')}</p>
      ) : (
        <>
          <CopyField
            label={t('envelopeScheme')}
            value={envelope.scheme}
            testId={`record-item-${itemIdx}-scheme`}
          />
          <CopyField
            label={t('envelopeAead')}
            labelHint={t('envelopeAeadTip')}
            value={envelope.aead}
            testId={`record-item-${itemIdx}-aead`}
          />
          {envelope.kem ? (
            <CopyField
              label={t('envelopeKem')}
              labelHint={t('envelopeKemTip')}
              value={envelope.kem}
              testId={`record-item-${itemIdx}-kem`}
            />
          ) : null}
          <CopyField
            label={t('envelopeNonce')}
            labelHint={t('envelopeNonceTip')}
            value={envelope.nonce_hex}
            testId={`record-item-${itemIdx}-nonce`}
          />
          {/* A file with a passphrase has no recipients. */}
          {slots > 0 ? (
            <>
              <PlainField label={t('envelopeSlots')} testId={`record-item-${itemIdx}-slot-count`}>
                {t('envelopeSlotCount', { n: slots })}
              </PlainField>
              <p className="text-xs text-muted-foreground">{t('envelopeSlotsNote')}</p>
            </>
          ) : null}
          {envelope.has_passphrase ? (
            <p
              className="text-xs text-muted-foreground"
              data-testid={`record-item-${itemIdx}-passphrase`}
            >
              {t('envelopePassphrase')}
            </p>
          ) : null}
        </>
      )}
    </div>
  );
}

function FileTechnics({ item }: { readonly item: ItemDetailDto_Serialize }): ReactElement {
  const t = useTranslations('recordDetail');
  return (
    <DetailSection
      heading={t('fileItem', { n: item.item_idx + 1 })}
      testId={`record-item-${item.item_idx}-technics`}
    >
      <div className="flex flex-col gap-1">
        <Hashes item={item} />
        {item.uris.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t('noUris')}</p>
        ) : (
          item.uris.map((uri, index) => (
            <CopyField
              key={uri}
              label={t('urisLabel')}
              value={uri}
              testId={`record-item-${item.item_idx}-uri-${index}`}
              copyLabel={t('copyUriAria')}
            />
          ))
        )}
        {item.envelope ? <Envelope envelope={item.envelope} itemIdx={item.item_idx} /> : null}
      </div>
    </DetailSection>
  );
}

function BatchTechnics({ batch }: { readonly batch: MerkleCommitDto }): ReactElement {
  const t = useTranslations('recordDetail');
  return (
    <DetailSection heading={t('batch')} testId="record-batch-technics">
      <div className="flex flex-col gap-1">
        <CopyField label={t('batchRoot')} value={batch.root_hex} testId="record-batch-root" />
        <CopyField label={t('batchAlg')} value={batch.alg} testId="record-batch-alg" />
      </div>
    </DetailSection>
  );
}

// What is around the record and inside it: the record it replaces or was replaced by, if
// there is any, and the technical details. `children` are parts of the screen's own, all
// there is while the record is not among the gateway's.
export function RecordTechnics({
  record,
  children,
}: {
  readonly record: RecordDetailDto_Serialize | null;
  readonly children?: ReactNode;
}): ReactElement {
  const t = useTranslations('recordDetail');
  const graph = record?.graph ?? null;
  const full = record?.full ?? null;
  return (
    <>
      {graph !== null && (graph.predecessor !== null || graph.successors.length > 0) ? (
        <SupersedeGraph graph={graph} />
      ) : null}
      <Disclosure label={t('technical')} testId="record-technical">
        {full === null ? null : (
          <>
            <Meta meta={full.record} />
            <Signatures signatures={full.signatures} />
            {full.items.map((item) => (
              <FileTechnics key={item.item_idx} item={item} />
            ))}
            {full.record.merkle.map((batch) => (
              <BatchTechnics key={batch.root_hex} batch={batch} />
            ))}
          </>
        )}
        {children}
      </Disclosure>
    </>
  );
}
