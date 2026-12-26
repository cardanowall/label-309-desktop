// The drafts: what the composer had, put aside. One is opened back into the composer,
// where it gets a new price; nothing is ever published from here.

import { FilePen, FileText, Files, FileLock2, Trash2, type LucideIcon } from 'lucide-react';
import { useEffect, type ReactElement } from 'react';
import { useFormatter, useTranslations } from 'use-intl';

import { ActionButton, ContextActions, type Action } from './actions';
import { SinglePaneFrame } from './list-detail-frame';
import { ReadingFailed } from './list-end';
import { RecordIcon } from './record-detail';
import { ContextMenu, ContextMenuContent, ContextMenuTrigger } from './ui/context-menu';
import { EmptyState } from './ui/empty-state';
import { useContentTitle } from './unfinished-publication';
import type { DraftDto } from '../bindings';
import { useIsShown } from '../hooks/use-is-shown';
import { useOutcome } from '../hooks/use-outcome';
import { blockTimeSeconds } from '../lib/block-time';
import { useComposeStore } from '../stores/compose-store';
import { useRouteStore } from '../stores/route-store';
import { useToastStore } from '../stores/toast-store';

const ICONS: Record<DraftDto['kind'], LucideIcon> = {
  merkle: Files,
  sealed: FileLock2,
  public: FileText,
};

// Who could read what it publishes.
function useAudience(): (draft: DraftDto) => string {
  const t = useTranslations('drafts');
  const tSent = useTranslations('sent');
  return ({ kind, mode, contacts, seal_to_self: isForSelf, recipient_count: recipients }) => {
    if (kind === 'merkle') return t('kindMerkle');
    if (mode === 'public') return tSent('publicRecord');
    if (mode === 'hashes-only') return t('hashesOnly');
    if (mode === 'passphrase') return tSent('withPassphrase');
    if (contacts.length > 0) {
      return tSent('forContacts', {
        names: contacts.slice(0, 2).join(', '),
        more: recipients - Math.min(contacts.length, 2),
      });
    }
    if (recipients > 0) return tSent('recipientCount', { n: recipients });
    return isForSelf ? tSent('forAuthor') : t('forNobody');
  };
}

function DraftRow({
  draft,
  onOpen,
  onDelete,
}: {
  readonly draft: DraftDto;
  readonly onOpen: () => void;
  readonly onDelete: () => void;
}): ReactElement {
  const t = useTranslations('drafts');
  const tChrome = useTranslations('chrome');
  const format = useFormatter();
  const titleOf = useContentTitle();
  const audienceOf = useAudience();
  const savedAt = blockTimeSeconds(draft.updated_at);
  const isEmpty = draft.files.length === 0 && draft.leaf_count === 0;
  const open: Action = { id: 'open', label: t('open'), icon: FilePen, run: onOpen };
  const remove: Action = {
    id: 'delete',
    label: t('delete'),
    icon: Trash2,
    isDestructive: true,
    startsGroup: true,
    run: onDelete,
  };
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <li
          data-testid={`draft-row-${draft.id}`}
          data-kind={draft.kind}
          className="group flex items-center gap-2 border-b border-border/60 pr-3 last:border-b-0 hover:bg-foreground/4 data-[state=open]:bg-foreground/4"
        >
          {/* Raw <button>: the row itself, over all of its width. */}
          <button
            type="button"
            onClick={onOpen}
            data-testid="draft-open"
            className="flex min-w-0 flex-1 items-center gap-3 rounded-md px-4 py-3 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <span className="size-8 shrink-0">
              <RecordIcon icon={ICONS[draft.kind]} />
            </span>
            <span className="flex min-w-0 flex-1 flex-col gap-0.5">
              <span className="truncate text-sm font-medium text-foreground">
                {isEmpty ? t('titleEmpty') : titleOf(draft.files, draft.leaf_count)}
              </span>
              <span className="truncate text-xs text-muted-foreground">{audienceOf(draft)}</span>
            </span>
            {savedAt === null ? null : (
              <span className="shrink-0 text-xs text-muted-foreground">
                {format.relativeTime(new Date(savedAt * 1000), Date.now())}
              </span>
            )}
          </button>
          <ActionButton action={remove} />
        </li>
      </ContextMenuTrigger>
      <ContextMenuContent aria-label={tChrome('moreActions')}>
        <ContextActions actions={[open, remove]} />
      </ContextMenuContent>
    </ContextMenu>
  );
}

export function DraftsView(): ReactElement {
  const t = useTranslations('drafts');
  const tChrome = useTranslations('chrome');
  const { drafts, draftsPhase, refreshDrafts, loadDraft, deleteDraft } = useComposeStore();
  const navigate = useRouteStore((s) => s.navigate);
  const say = useOutcome();
  const tell = useToastStore((s) => s.say);

  useEffect(() => void refreshDrafts(), [refreshDrafts]);

  // Who has gone elsewhere is not taken to the composer.
  const isShown = useIsShown();

  const open = async (id: string): Promise<void> => {
    const opening = await loadDraft(id);
    if (opening === 'opened') {
      if (isShown.current) navigate('compose');
    } else if (opening !== 'overtaken') {
      tell({ tone: 'problem', text: t('notOpened', { reason: opening }) });
    }
  };

  const remove = async (id: string): Promise<void> => {
    const restore = await deleteDraft(id);
    await say(
      Promise.resolve(restore !== null),
      restore === null ? undefined : { text: t('deletedDone'), undo: restore },
    );
  };

  return (
    <SinglePaneFrame ariaLabel={t('listHeading')}>
      {drafts.length > 0 ? (
        <ul
          className="mx-auto my-4 w-[calc(100%-2rem)] max-w-3xl overflow-hidden rounded-lg border border-border bg-card"
          aria-label={tChrome('paneList', { name: t('listHeading') })}
        >
          {drafts.map((draft) => (
            <DraftRow
              key={draft.id}
              draft={draft}
              onOpen={() => void open(draft.id)}
              onDelete={() => void remove(draft.id)}
            />
          ))}
        </ul>
      ) : draftsPhase === 'ready' ? (
        <EmptyState
          testId="drafts-empty"
          icon={<FileText size={28} aria-hidden="true" className="text-muted-foreground" />}
          title={t('emptyTitle')}
          body={t('emptyBody')}
        />
      ) : null}
      {draftsPhase === 'failed' ? (
        <div className="mx-auto w-full max-w-3xl px-1">
          <ReadingFailed onRetry={() => void refreshDrafts()} testId="drafts" />
        </div>
      ) : null}
    </SinglePaneFrame>
  );
}
