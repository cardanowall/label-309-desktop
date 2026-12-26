// The "Open with passphrase" of one file sealed with a passphrase. It needs no
// identity and no unlocked vault: whoever has the passphrase may open it.
//
// SECRETS: the passphrase lives only in the form, which is mounted anew each time the
// dialog opens and is gone when it closes. It is passed to the command that opens the
// file and to nothing else: saving works on the open file and does not ask for it.
//
// HONESTY: the core's `wrong-passphrase` covers BOTH a wrong passphrase and a damaged
// file, which look the same to the cipher, so the text names both and never claims to
// know which.

import { KeyRound } from 'lucide-react';
import { useEffect, useRef, useState, type FormEvent, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { OpenedFileView, OpeningStatus, SaveFileButton } from './opened-file';
import { Button } from './ui/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from './ui/dialog';
import { Input } from './ui/input';
import { commands, type RecordKey } from '../bindings';
import { recordKeyOf } from '../lib/record-key';
import { useLockStore } from '../stores/lock-store';
import {
  itemAddress,
  useOpenedFile,
  useOpenedStore,
  type OpenCommand,
  type OpenedFile,
} from '../stores/opened-store';

// The file is saved while it is open, so nothing is ever opened for a save here.
const NOTHING_TO_OPEN: OpenCommand = () => Promise.reject(new Error('the file is open'));

export function PassphraseOpenControl({
  record,
  itemIdx,
}: {
  readonly record: RecordKey;
  readonly itemIdx: number;
}): ReactElement {
  const t = useTranslations('passphraseOpen');
  const address = itemAddress(record, itemIdx);
  const file = useOpenedFile(address);
  const cancel = useOpenedStore((s) => s.cancel);
  const close = useOpenedStore((s) => s.close);
  const [dialogOpen, setDialogOpen] = useState(false);
  // Where the keyboard goes when what it was on goes away: back to the button that
  // opened the dialog, and to this place once the file is open and has no such button.
  const placeRef = useRef<HTMLDivElement | null>(null);
  const openButtonRef = useRef<HTMLButtonElement | null>(null);
  const keepFocus = (): void =>
    (openButtonRef.current ?? placeRef.current)?.focus({ preventScroll: true });

  // Locking puts secrets away, and a passphrase typed but not sent is one. Only the
  // moment of locking matters: a passphrase needs no vault, so the dialog also opens
  // while the vault is locked.
  useEffect(
    () =>
      useLockStore.subscribe((now, before) => {
        if (now.locks !== before.locks) setDialogOpen(false);
      }),
    [],
  );

  const onDialogOpenChange = (next: boolean): void => {
    // Whoever closes the dialog no longer waits for the file.
    if (!next) cancel(address);
    setDialogOpen(next);
  };

  return (
    <div
      ref={placeRef}
      tabIndex={-1}
      className="flex flex-col gap-2 outline-none"
      data-testid={`record-item-passphrase-open-${itemIdx}`}
    >
      <div className="flex flex-wrap items-center gap-2">
        {file.opened === null ? (
          <Button
            ref={openButtonRef}
            variant="default"
            size="sm"
            onClick={() => setDialogOpen(true)}
            data-testid={`record-item-open-passphrase-${itemIdx}`}
          >
            <KeyRound size={14} aria-hidden="true" />
            <span>{t('open')}</span>
          </Button>
        ) : (
          <SaveFileButton
            address={address}
            file={file}
            command={NOTHING_TO_OPEN}
            onSave={keepFocus}
          />
        )}
      </div>
      <Dialog open={dialogOpen} onOpenChange={onDialogOpenChange}>
        <DialogContent
          closeLabel={t('cancel')}
          data-testid="passphrase-open-dialog"
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            keepFocus();
          }}
        >
          {dialogOpen ? (
            <PassphraseOpenForm
              record={record}
              itemIdx={itemIdx}
              file={file}
              onOpened={() => setDialogOpen(false)}
            />
          ) : null}
        </DialogContent>
      </Dialog>
      <OpenedFileView
        file={file}
        onClose={() => {
          placeRef.current?.focus({ preventScroll: true });
          close(address);
        }}
      />
    </div>
  );
}

// The dialog's body: the passphrase, the download it started, and the reason nothing
// opened. The passphrase stays in its field for another try, because most of them are
// typing errors.
function PassphraseOpenForm({
  record,
  itemIdx,
  file,
  onOpened,
}: {
  readonly record: RecordKey;
  readonly itemIdx: number;
  readonly file: OpenedFile;
  readonly onOpened: () => void;
}): ReactElement {
  const t = useTranslations('passphraseOpen');
  const address = itemAddress(record, itemIdx);
  const open = useOpenedStore((s) => s.open);
  const [passphrase, setPassphrase] = useState('');
  // Whether this form has tried: a reason left from the last time is not about it.
  const [tried, setTried] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const busy = file.downloadId !== null;
  const wrong = tried && file.failure === 'wrong-passphrase';

  const submit = async (event: FormEvent): Promise<void> => {
    event.preventDefault();
    if (busy || passphrase.length === 0) return;
    setTried(true);
    const isOpen = await open(address, (downloadId, locks) =>
      commands.openPassphraseItem(downloadId, recordKeyOf(record), itemIdx, passphrase, locks),
    );
    if (isOpen) onOpened();
    else inputRef.current?.focus();
  };

  return (
    <form
      onSubmit={(e) => void submit(e)}
      className="flex flex-col gap-4"
      data-testid="passphrase-open-form"
    >
      <DialogHeader>
        <DialogTitle>{t('title')}</DialogTitle>
        <DialogDescription>{t('body')}</DialogDescription>
      </DialogHeader>

      <label className="flex flex-col gap-1.5 text-sm">
        <span className="font-medium text-foreground">{t('fieldLabel')}</span>
        <Input
          ref={inputRef}
          type="password"
          autoComplete="off"
          autoFocus
          value={passphrase}
          onChange={(e) => setPassphrase(e.target.value)}
          placeholder={t('placeholder')}
          aria-invalid={wrong}
          aria-describedby={wrong ? 'passphrase-open-error' : undefined}
          data-testid="passphrase-open-input"
        />
      </label>

      {wrong ? (
        <p
          id="passphrase-open-error"
          role="alert"
          data-testid="passphrase-open-error"
          className="text-sm text-destructive-text"
        >
          {t('wrongPassphrase')}
        </p>
      ) : tried ? (
        <OpeningStatus file={file} />
      ) : null}

      <DialogFooter>
        <DialogClose asChild>
          <Button type="button" variant="outline" data-testid="passphrase-open-cancel">
            {t('cancel')}
          </Button>
        </DialogClose>
        <Button
          type="submit"
          disabled={busy || passphrase.length === 0}
          data-testid="passphrase-open-submit"
        >
          <KeyRound aria-hidden="true" />
          <span>{t('submit')}</span>
        </Button>
      </DialogFooter>
    </form>
  );
}
