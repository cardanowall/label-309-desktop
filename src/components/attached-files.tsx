// Files the user attached to something, and the button that adds more.

import { File, Loader2, Plus, X } from 'lucide-react';
import { memo, type ReactElement, type ReactNode } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { ChosenFileDto } from '../bindings';
import { commands } from '../bindings';
import { formatBytes } from '../lib/format-bytes';
import { isOk } from '../lib/ipc';
import { isNotRead, type AttachedFile } from '../stores/attached-files';
import { Button } from './ui/button';

// Have the user choose files in the dialog of the system. The core takes them, and the
// window gets their numbers and names.
export async function chooseFiles(onAdd: (files: readonly ChosenFileDto[]) => void): Promise<void> {
  const result = await commands.pickFiles();
  if (isOk(result) && result.data.length > 0) onAdd(result.data);
}

export function AddFilesButton({
  label,
  onAdd,
  testId,
}: {
  readonly label: string;
  readonly onAdd: (files: readonly ChosenFileDto[]) => void;
  readonly testId: string;
}): ReactElement {
  return (
    <Button
      variant="outline"
      size="sm"
      onClick={() => void chooseFiles(onAdd)}
      data-testid={testId}
      className="self-start"
    >
      <Plus aria-hidden="true" />
      {label}
    </Button>
  );
}

export function AttachedFiles({
  files,
  onRemove,
  noteOf,
  testId,
}: {
  readonly files: readonly AttachedFile[];
  readonly onRemove: (id: number) => void;
  // What there is to say of a file that was read. Without it, its size.
  readonly noteOf?: ((file: AttachedFile) => ReactNode) | undefined;
  // The prefix of the test ids.
  readonly testId: string;
}): ReactElement {
  return (
    <ul className="overflow-hidden rounded-lg border border-border bg-card">
      {files.map((file) => (
        <FileRow
          key={file.id}
          file={file}
          note={file.status === 'done' ? noteOf?.(file) : undefined}
          onRemove={onRemove}
          testId={testId}
        />
      ))}
    </ul>
  );
}

// There can be thousands of rows, and each file that was read changes one of them.
const FileRow = memo(function FileRow({
  file,
  note,
  onRemove,
  testId,
}: {
  readonly file: AttachedFile;
  readonly note: ReactNode;
  readonly onRemove: (id: number) => void;
  readonly testId: string;
}): ReactElement {
  const t = useTranslations('compose');
  const locale = useLocale();
  return (
    <li
      data-testid={`${testId}-row`}
      data-status={file.status}
      className="flex items-center gap-2.5 border-b border-border/60 py-1.5 pr-2 pl-3 last:border-b-0"
    >
      {file.status === 'hashing' ? (
        <Loader2
          size={16}
          aria-hidden="true"
          className="shrink-0 text-muted-foreground motion-safe:animate-spin"
        />
      ) : (
        <File size={16} aria-hidden="true" className="shrink-0 text-muted-foreground" />
      )}
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="truncate text-sm text-foreground" title={file.folder}>
          {file.name}
        </span>
        {isNotRead(file) ? (
          <span
            role="alert"
            data-testid={`${testId}-error`}
            className="text-xs text-destructive-text"
          >
            {t(file.status === 'changed' ? 'fileChanging' : 'fileError')}
          </span>
        ) : null}
      </span>
      {isNotRead(file) ? null : (
        <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
          {file.status === 'hashing' ? t('fileHashing') : (note ?? formatBytes(file.size, locale))}
        </span>
      )}
      <Button
        variant="ghost"
        size="icon-sm"
        onClick={() => onRemove(file.id)}
        aria-label={t('fileRemove', { name: file.name })}
        title={t('fileRemove', { name: file.name })}
        data-testid={`${testId}-remove`}
      >
        <X aria-hidden="true" />
      </Button>
    </li>
  );
});
