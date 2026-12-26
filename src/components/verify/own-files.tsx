// The files of the user's own, each with whether it is one that what is checked is about.

import { CircleCheck } from 'lucide-react';
import { type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { formatBlockTime } from '../../lib/block-time';
import { findFile, type HashOfContent, type Likeness } from '../../lib/own-file';
import type { AttachedFile } from '../../stores/attached-files';
import { useVerifyStore, type Subject } from '../../stores/verify-store';
import { AddFilesButton, AttachedFiles } from '../attached-files';
import { DetailSection } from '../detail';
import { KeepsFocus } from '../keeps-focus';
import { RowState, type StateTone } from '../row-state';

// What they are compared with.
export interface Evidence {
  // The hashes of every content it is about.
  readonly contents: readonly (readonly HashOfContent[])[];
  // Whether it also has lists, of whose hashes only the root is known.
  readonly hasLists: boolean;
  // When it was published, in unix seconds. Null when that is not established.
  readonly provenAt: string | null;
}

const TONES: Record<Likeness, StateTone> = { same: 'good', other: 'bad', unknown: 'unknown' };

export function OwnFiles({
  subject,
  evidence,
  isHeldOver,
}: {
  readonly subject: Subject;
  // Null while there is nothing to compare them with.
  readonly evidence: Evidence | null;
  readonly isHeldOver: boolean;
}): ReactElement {
  const t = useTranslations('verify');
  const locale = useLocale();
  const files = useVerifyStore((s) => s.files[subject]);
  const addFiles = useVerifyStore((s) => s.addFiles);
  const removeFile = useVerifyStore((s) => s.removeFile);

  const read = files.filter((file) => file.status === 'done');
  const found = new Map(
    evidence === null ? [] : read.map((file) => [file.id, findFile(file, evidence.contents)]),
  );
  const proven = read.filter((file) => found.get(file.id)?.likeness === 'same');
  const isOneInList = evidence?.hasLists === true && proven.length < read.length;

  const noteOf = (file: AttachedFile): ReactElement | null => {
    const one = found.get(file.id);
    if (evidence === null || one === undefined) return null;
    // What is none of the files may be in a list, so that says nothing bad about it.
    const mayBeInList = one.likeness === 'other' && evidence.hasLists;
    const kind = {
      same: evidence.contents.length === 1 ? 'only' : 'one',
      other: mayBeInList ? 'list' : 'none',
      unknown: 'unknown',
    }[one.likeness];
    return (
      <RowState
        tone={TONES[mayBeInList ? 'unknown' : one.likeness]}
        state={mayBeInList ? 'none-of-files' : one.likeness}
      >
        {t('ownState', { kind, subject, n: (one.place ?? 0) + 1 })}
      </RowState>
    );
  };

  return (
    <DetailSection heading={t('ownHeading')} testId={`verify-own-${subject}`}>
      <p className="text-sm text-muted-foreground">
        {isHeldOver ? t('ownHeldOver') : t('ownHint', { subject })}
      </p>
      <KeepsFocus className="flex flex-col gap-2">
        {files.length > 0 ? (
          <AttachedFiles
            files={files}
            onRemove={(id) => removeFile(subject, id)}
            noteOf={noteOf}
            testId="verify-own-file"
          />
        ) : null}
        {evidence !== null && evidence.provenAt !== null && proven[0] !== undefined ? (
          <p
            role="status"
            data-testid="verify-own-proven"
            className="flex items-start gap-2 rounded-lg bg-success/10 p-3 text-sm text-success-text"
          >
            <CircleCheck size={16} aria-hidden="true" className="mt-0.5 shrink-0" />
            <span>
              {t('ownProven', {
                count: proven.length,
                name: proven[0].name,
                when: formatBlockTime(evidence.provenAt, locale),
              })}
            </span>
          </p>
        ) : null}
        {isOneInList ? (
          <p role="note" data-testid="verify-own-lists" className="text-sm text-muted-foreground">
            {t('ownLists')}
          </p>
        ) : null}
        <AddFilesButton
          label={t('ownAdd')}
          onAdd={(chosen) => addFiles(subject, chosen)}
          testId="verify-own-add"
        />
      </KeepsFocus>
    </DetailSection>
  );
}
