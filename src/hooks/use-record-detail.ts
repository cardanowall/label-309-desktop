// The record in one transaction, as a detail pane shows it.

import { useQuery } from '@tanstack/react-query';

import type { RecordDetailDto_Serialize } from '../bindings';
import { commands } from '../bindings';
import { isErr } from '../lib/ipc';
import { useChangesStore } from '../stores/changes-store';

export type RecordDetailState =
  | { readonly status: 'none' | 'loading' | 'failed'; readonly record: null }
  // The gateway's records do not have it, or do not have it yet.
  | { readonly status: 'absent'; readonly record: null }
  | { readonly status: 'ready'; readonly record: RecordDetailDto_Serialize };

async function readRecord(txHash: string): Promise<RecordDetailDto_Serialize | null> {
  const result = await commands.recordDetail(txHash);
  if (isErr(result)) throw new Error(result.error.code);
  return result.data;
}

// Read the record in `txHash` and keep it current. While it is read again it stays as it
// was; another transaction starts with nothing.
export function useRecordDetail(txHash: string | null): RecordDetailState {
  const records = useChangesStore((s) => s.records);
  const feed = useChangesStore((s) => s.feed);
  // What has to stay the same for the record to be the same one.
  const which = `${feed}:${txHash}`;
  const { data, isError } = useQuery({
    queryKey: ['record', which, records],
    queryFn: () => readRecord(txHash!),
    enabled: txHash !== null,
    placeholderData: (previous, query) => (query?.queryKey[1] === which ? previous : undefined),
    // Kept only as long as it is shown: the next change makes it old.
    gcTime: 0,
  });
  if (txHash === null) return { status: 'none', record: null };
  if (data === undefined) return { status: isError ? 'failed' : 'loading', record: null };
  return data === null ? { status: 'absent', record: null } : { status: 'ready', record: data };
}
