// What can be done with a record on every screen that shows one.

import { FileDown, Replace, Search, ShieldCheck } from 'lucide-react';
import { useMemo } from 'react';
import { useTranslations } from 'use-intl';

import { commands, type DeploymentNetwork, type RecordBytesDto } from '../bindings';
import type { Action } from '../components/actions';
import { isErr, settled } from '../lib/ipc';
import { useComposeStore } from '../stores/compose-store';
import { useExplorerStore } from '../stores/explorer-store';
import { useRouteStore } from '../stores/route-store';
import { useToastStore } from '../stores/toast-store';
import { useVerifyStore } from '../stores/verify-store';

export interface RecordActions {
  // Check the record in a transaction against public sources, on the screen for that.
  // `sha256` is of the bytes the user has seen as that record, to be told if the chain has
  // others there. Without a `network` it is on that of the active gateway.
  readonly verify: (txHash: string, sha256: string | null, network?: DeploymentNetwork) => Action;
  readonly showInExplorer: (txHash: string) => Action;
  // Begin a record that replaces this one. While something is being published, the
  // composer shows that instead.
  readonly supersede: (txHash: string) => Action;
  // Save the bytes of the record as they are on the chain.
  readonly saveBytes: (of: RecordBytesDto) => Action;
}

export function useRecordActions(): RecordActions {
  const t = useTranslations('recordDetail');
  const navigate = useRouteStore((s) => s.navigate);
  const say = useToastStore((s) => s.say);
  return useMemo(() => {
    const saveBytes = async (of: RecordBytesDto): Promise<void> => {
      const result = await settled(commands.exportRecordCbor(of));
      if (isErr(result)) {
        const isMissing = result.error.code === 'record-not-stored';
        say({
          tone: 'problem',
          text: t(isMissing ? 'exportCborNotMirrored' : 'exportCborFailed'),
        });
      } else if (result.data.written) {
        say({
          tone: 'done',
          text: t('exportCborSaved', { name: result.data.path_basename ?? '' }),
        });
      }
    };
    return {
      verify: (txHash, sha256, network) => ({
        id: 'verify',
        label: t('verify'),
        icon: ShieldCheck,
        run: () => {
          useVerifyStore.getState().showRecord(txHash, network ?? null, sha256);
          navigate('verify');
        },
      }),
      showInExplorer: (txHash) => ({
        id: 'explorer',
        label: t('showInExplorer'),
        icon: Search,
        run: () => {
          // Found by its transaction, it is there however old it is.
          void useExplorerStore.getState().setSearch(txHash);
          navigate('explorer');
        },
      }),
      supersede: (txHash) => ({
        id: 'supersede',
        label: t('supersedeThis'),
        icon: Replace,
        run: () => {
          useComposeStore.getState().prefillSupersede(txHash);
          navigate('compose');
        },
      }),
      saveBytes: (of) => ({
        id: 'save-bytes',
        label: t('exportCbor'),
        icon: FileDown,
        run: () => void saveBytes(of),
      }),
    };
  }, [t, navigate, say]);
}
