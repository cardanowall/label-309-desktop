// What every way of opening a file has in common once it is started: the progress of
// the download, the reason it did not open, saving, and the preview. The controls
// around it differ only in the button that opens and in what it needs (an identity, a
// passphrase, nothing).

import { Download } from 'lucide-react';
import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { DownloadStatus } from './download-status';
import { PreviewPanel } from './preview-panel';
import { Button } from './ui/button';
import { useSaveOpened } from '../hooks/use-save-opened';
import { toIcuSelectKey } from '../lib/icu-select';
import type { OpenCommand, OpenedFile } from '../stores/opened-store';

// Save the file, opening it for this if it is not open.
export function SaveFileButton({
  address,
  file,
  command,
  disabled = false,
  onSave,
}: {
  readonly address: string;
  readonly file: OpenedFile;
  readonly command: OpenCommand;
  readonly disabled?: boolean;
  // Called as the save begins.
  readonly onSave: () => void;
}): ReactElement {
  const t = useTranslations('openedFile');
  const { save } = useSaveOpened();
  const off = disabled || file.saving !== null;
  return (
    <Button
      variant="outline"
      size="sm"
      onClick={() => {
        onSave();
        save(address, command);
      }}
      disabled={off}
      aria-disabled={off ? 'true' : undefined}
      data-testid="opened-file-save"
    >
      <Download size={14} aria-hidden="true" />
      <span>{file.saving !== null ? t('saving') : t('save')}</span>
    </Button>
  );
}

// The running download, or why the last one opened nothing.
export function OpeningStatus({
  file,
  onCancel,
}: {
  readonly file: OpenedFile;
  readonly onCancel?: (() => void) | undefined;
}): ReactElement | null {
  const t = useTranslations('openedFile');
  if (file.downloadId !== null) {
    return <DownloadStatus downloadId={file.downloadId} onCancel={onCancel} />;
  }
  if (file.failure !== null) {
    return (
      <p
        role="alert"
        data-testid="opened-file-failure"
        data-code={file.failure}
        className="text-sm text-destructive-text"
      >
        {t('failure', { reason: toIcuSelectKey(file.failure) })}
      </p>
    );
  }
  return null;
}

// How the last save went, and the open file itself.
export function OpenedFileView({
  file,
  onClose,
}: {
  readonly file: OpenedFile;
  readonly onClose: () => void;
}): ReactElement {
  const t = useTranslations('openedFile');
  const tConfirm = useTranslations('confirm');
  const { saved, opened } = file;
  return (
    <>
      {saved !== null ? (
        <p
          role={saved.kind === 'failed' ? 'alert' : 'status'}
          data-testid="opened-file-saved"
          data-outcome={saved.kind}
          className={
            saved.kind === 'failed'
              ? 'text-sm text-destructive-text'
              : 'break-words text-sm text-muted-foreground'
          }
        >
          {saved.kind === 'saved'
            ? t('savedAs', { name: saved.fileName })
            : saved.kind === 'declined'
              ? tConfirm('declined')
              : t('saveFailed')}
        </p>
      ) : null}
      {opened !== null ? <PreviewPanel open={opened} onClose={onClose} /> : null}
    </>
  );
}
