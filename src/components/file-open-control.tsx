// The "Preview" and "Save" of one file that opens without asking for anything: a
// public one, which anyone may fetch, or one sealed to an identity of the user, whose
// key is in the unlocked vault.
//
// The core shows or saves a file only after comparing it with the hash in the record,
// so a gateway that serves something else gets it refused.

import { Eye } from 'lucide-react';
import { useRef, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { OpenedFileView, OpeningStatus, SaveFileButton } from './opened-file';
import { Button } from './ui/button';
import { useOpenedFile, useOpenedStore, type OpenCommand } from '../stores/opened-store';

export function FileOpenControl({
  address,
  command,
  disabled = false,
}: {
  // Where the open file is kept: see `itemAddress` and `sealedItemAddress`.
  readonly address: string;
  readonly command: OpenCommand;
  // The vault is locked and the file needs a key from it.
  readonly disabled?: boolean;
}): ReactElement {
  const t = useTranslations('openedFile');
  const file = useOpenedFile(address);
  const open = useOpenedStore((s) => s.open);
  const cancel = useOpenedStore((s) => s.cancel);
  const close = useOpenedStore((s) => s.close);
  // Every button here goes away when it is used. The place they stand in keeps the
  // keyboard, so that the next Tab goes on from here and not from the top of the window.
  const placeRef = useRef<HTMLDivElement | null>(null);
  const keepFocus = (): void => placeRef.current?.focus({ preventScroll: true });
  return (
    <div
      ref={placeRef}
      tabIndex={-1}
      className="flex flex-col gap-2 outline-none"
      data-testid="file-open-control"
    >
      {file.downloadId === null ? (
        <div className="flex flex-wrap items-center gap-2">
          {file.opened === null ? (
            <Button
              variant="default"
              size="sm"
              onClick={() => {
                keepFocus();
                void open(address, command);
              }}
              disabled={disabled || file.saving !== null}
              aria-disabled={disabled || file.saving !== null ? 'true' : undefined}
              data-testid="file-open"
            >
              <Eye size={14} aria-hidden="true" />
              <span>{t('preview')}</span>
            </Button>
          ) : null}
          <SaveFileButton
            address={address}
            file={file}
            command={command}
            disabled={disabled}
            onSave={keepFocus}
          />
        </div>
      ) : null}
      <OpeningStatus
        file={file}
        onCancel={() => {
          keepFocus();
          cancel(address);
        }}
      />
      <OpenedFileView
        file={file}
        onClose={() => {
          keepFocus();
          close(address);
        }}
      />
    </div>
  );
}
