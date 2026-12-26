// A backup as the core tells of it.

import type { ArchivedDataDto, ArchivePreviewDto_Serialize, ArchiveTakenDto } from '../bindings';

const NOTHING: ArchivedDataDto = {
  contacts: 0,
  contacts_replaced: 0,
  blocked_senders: 0,
  marks: 0,
  sent: 0,
  sent_updated: 0,
  publications: 0,
  publications_updated: 0,
  publications_ended: 0,
  drafts: 0,
  drafts_in_both: 0,
  gateways: [],
};

type Changes<T> = Partial<Omit<T, 'data'>> & { readonly data?: Partial<ArchivedDataDto> };

export function backupWith({
  data,
  ...changes
}: Changes<ArchivePreviewDto_Serialize> = {}): ArchivePreviewDto_Serialize {
  return {
    created_at: '1766700000',
    identities: null,
    keys: null,
    conflicts: [],
    ...changes,
    data: { ...NOTHING, ...data },
  };
}

export function takenWith({ data, ...changes }: Changes<ArchiveTakenDto> = {}): ArchiveTakenDto {
  return {
    identities: 0,
    keys: 0,
    without_key: [],
    ...changes,
    data: { ...NOTHING, ...data },
  };
}
