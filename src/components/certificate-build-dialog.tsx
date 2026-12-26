// Making an inclusion certificate for some of a list that was published from here.
//
// What it is for is chosen by the files themselves, which the core finds in the list, or
// by number, for a list that was made of hashes. The core makes the certificate and saves
// it where the user says.

import { useEffect, useId, useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import { AddFilesButton, AttachedFiles } from './attached-files';
import { KeepsFocus } from './keeps-focus';
import { RowState } from './row-state';
import { Button } from './ui/button';
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from './ui/dialog';
import { Input } from './ui/input';
import { SegmentedControl, SegmentedControlItem } from './ui/segmented-control';
import { commands, type CertificateLeavesDto, type ChosenFileDto } from '../bindings';
import { formatBytes } from '../lib/format-bytes';
import { isErr, settled } from '../lib/ipc';
import { attachFiles, type AttachedFile } from '../stores/attached-files';
import { newDownloadId, useDownloadStore } from '../stores/download-store';
import { useToastStore } from '../stores/toast-store';

type Way = 'files' | 'number';

const PROBLEMS = {
  'not-confirmed-yet': 'buildNotConfirmed',
  'leaves-unavailable': 'buildNoLeaves',
  'content-mismatch': 'buildOtherRecord',
  'tx-not-found': 'buildNoAnswer',
  'verify-unavailable': 'buildNoAnswer',
} as const;
type Problem = (typeof PROBLEMS)[keyof typeof PROBLEMS] | 'buildFailed';

function problemOf(code: string): Problem {
  return code in PROBLEMS ? PROBLEMS[code as keyof typeof PROBLEMS] : 'buildFailed';
}

// The place in the list the user means by a number, counted from 0, or null when the list
// has no such number.
function placeOf(text: string, size: number): number | null {
  const number = /^\d+$/.test(text.trim()) ? Number(text) : 0;
  return number >= 1 && number <= size ? number - 1 : null;
}

function BuildForm({
  poeId,
  treeSize,
  onSaved,
}: {
  readonly poeId: string;
  readonly treeSize: number;
  readonly onSaved: () => void;
}): ReactElement {
  const t = useTranslations('certificate');
  const locale = useLocale();
  const say = useToastStore((s) => s.say);
  const numberHint = useId();
  const [way, setWay] = useState<Way>('files');
  const [files, setFiles] = useState<readonly AttachedFile[]>([]);
  const [list] = useState(() => {
    let kept: readonly AttachedFile[] = [];
    const change = (now: readonly AttachedFile[]): void => {
      kept = now;
      setFiles(now);
    };
    return { files: () => kept, change };
  });
  // Nobody waits for a file to be read once the dialog is closed.
  useEffect(() => () => list.change([]), [list]);
  const [number, setNumber] = useState('');
  // The readings of files that the core did not find in the list. A file that is chosen
  // again may have changed, and is asked about anew.
  const [missing, setMissing] = useState<ReadonlySet<number>>(new Set());
  const [problem, setProblem] = useState<Problem | null>(null);
  // The certificate that is being made. It waits for an explorer, and nobody waits for it
  // once the dialog is closed.
  const [making, setMaking] = useState<string | null>(null);
  const isSaving = making !== null;
  useEffect(
    () => () => {
      if (making !== null) useDownloadStore.getState().cancel(making);
    },
    [making],
  );

  const place = placeOf(number, treeSize);
  const isMissing = files.some(({ reading }) => missing.has(reading));
  const areFilesReady =
    files.length > 0 && !isMissing && files.every(({ status }) => status === 'done');
  const leaves: CertificateLeavesDto | null =
    way === 'files'
      ? areFilesReady
        ? { files: files.map(({ id }) => id) }
        : null
      : place === null
        ? null
        : { at: place };

  const add = (chosen: readonly ChosenFileDto[]): void => {
    setProblem(null);
    attachFiles(chosen, list);
  };
  const save = async (of: CertificateLeavesDto): Promise<void> => {
    const id = newDownloadId();
    setMaking(id);
    setProblem(null);
    const result = await settled(commands.exportCertificate(id, poeId, of));
    setMaking(null);
    if (isErr(result)) {
      if (result.error.code !== 'cancelled') setProblem(problemOf(result.error.code));
    } else if (result.data === 'not-saved') {
      // The user thought better of it.
    } else if (result.data.saved !== undefined) {
      say({ tone: 'done', text: t('buildSaved', { name: result.data.saved }) });
      onSaved();
    } else {
      const ids = new Set(result.data['not-in-list']);
      setMissing(new Set(files.filter(({ id }) => ids.has(id)).map(({ reading }) => reading)));
    }
  };

  return (
    <form
      className="contents"
      onSubmit={(event) => {
        event.preventDefault();
        if (leaves !== null && !isSaving) void save(leaves);
      }}
    >
      <div className="flex min-h-40 flex-col gap-3">
        <SegmentedControl
          value={way}
          onValueChange={(value) => {
            setWay(value as Way);
            setProblem(null);
          }}
          aria-label={t('buildBy')}
        >
          <SegmentedControlItem value="files" data-testid="certificate-build-by-files">
            {t('buildByFiles')}
          </SegmentedControlItem>
          <SegmentedControlItem value="number" data-testid="certificate-build-by-number">
            {t('buildByPlace')}
          </SegmentedControlItem>
        </SegmentedControl>
        {way === 'files' ? (
          <KeepsFocus className="flex flex-col gap-3">
            <p className="text-sm text-muted-foreground">{t('buildNames')}</p>
            {files.length > 0 ? (
              <AttachedFiles
                files={files}
                onRemove={(id) => list.change(list.files().filter((file) => file.id !== id))}
                noteOf={({ reading, size }) =>
                  missing.has(reading) ? (
                    <RowState tone="bad" state="not-in-list">
                      {t('notInList')}
                    </RowState>
                  ) : (
                    formatBytes(size, locale)
                  )
                }
                testId="certificate-build-file"
              />
            ) : null}
            <AddFilesButton
              label={t('buildChoose')}
              onAdd={add}
              testId="certificate-build-choose"
            />
          </KeepsFocus>
        ) : (
          <label className="flex flex-col gap-1.5 text-sm">
            <span id={numberHint} className="text-foreground">
              {t('buildPlaceLabel', { max: treeSize.toLocaleString(locale) })}
            </span>
            <Input
              inputMode="numeric"
              autoComplete="off"
              value={number}
              onChange={(event) => setNumber(event.target.value)}
              aria-labelledby={numberHint}
              aria-invalid={number.trim().length > 0 && place === null}
              data-testid="certificate-build-number"
              className="w-32"
            />
          </label>
        )}
        {way === 'files' && isMissing ? (
          <p
            role="alert"
            data-testid="certificate-build-not-in-list"
            className="text-sm text-destructive-text"
          >
            {t('buildNotInList')}
          </p>
        ) : null}
        {isSaving ? (
          <p role="status" className="text-sm text-muted-foreground">
            {t('buildReading')}
          </p>
        ) : null}
        {problem === null ? null : (
          <p
            role="alert"
            data-testid="certificate-build-problem"
            data-problem={problem}
            className="text-sm text-destructive-text"
          >
            {t(problem)}
          </p>
        )}
      </div>
      <DialogFooter>
        <DialogClose asChild>
          <Button type="button" variant="ghost" size="sm">
            {t('cancel')}
          </Button>
        </DialogClose>
        <Button
          type="submit"
          size="sm"
          disabled={leaves === null || isSaving}
          data-testid="certificate-build-save"
        >
          {t('buildSave')}
        </Button>
      </DialogFooter>
    </form>
  );
}

export function CertificateBuildDialog({
  poeId,
  treeSize,
}: {
  readonly poeId: string;
  readonly treeSize: number;
}): ReactElement {
  const t = useTranslations('certificate');
  const [isOpen, setIsOpen] = useState(false);
  return (
    <Dialog open={isOpen} onOpenChange={setIsOpen}>
      <DialogTrigger asChild>
        <Button variant="outline" size="sm" data-testid="certificate-build-open">
          {t('buildOpen')}
        </Button>
      </DialogTrigger>
      <DialogContent closeLabel={t('close')} data-testid="certificate-build-dialog">
        <DialogHeader>
          <DialogTitle>{t('buildTitle')}</DialogTitle>
          <DialogDescription>{t('buildBody')}</DialogDescription>
        </DialogHeader>
        <BuildForm poeId={poeId} treeSize={treeSize} onSaved={() => setIsOpen(false)} />
      </DialogContent>
    </Dialog>
  );
}
