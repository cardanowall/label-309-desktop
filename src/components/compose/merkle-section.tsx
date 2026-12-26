// The Merkle batch of the record: many hashes under one root. It goes beside the files,
// however those are protected, or alone. Its leaves are files, of which only the hashes
// are published, and then the lines that are typed.

import { useState, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { useOutcome } from '../../hooks/use-outcome';
import { cn } from '../../lib/cn';
import { useDropZone } from '../../lib/use-drop-zone';
import {
  areLeavesRead,
  leafCount,
  leavesProblem,
  useComposeStore,
} from '../../stores/compose-store';
import { Button } from '../ui/button';
import { Notice } from '../ui/notice';
import { Textarea } from '../ui/textarea';
import { AddFilesButton, AttachedFiles } from '../attached-files';
import { KeepsFocus } from '../keeps-focus';
import { CheckRow } from '../check-row';

function FileLeaves(): ReactElement {
  const t = useTranslations('compose');
  const files = useComposeStore((s) => s.merkleFiles);
  const add = useComposeStore((s) => s.addMerkleFiles);
  const remove = useComposeStore((s) => s.removeMerkleFile);
  const isFrozen = useComposeStore((s) => s.publishInFlight);
  const { zone, dragging } = useDropZone<HTMLDivElement>(add, isFrozen);
  return (
    <div
      {...zone}
      data-testid="compose-merkle-file-drop"
      className={cn(
        'rounded-lg border border-dashed p-3 motion-safe:transition-colors',
        dragging ? 'border-primary bg-primary/5' : 'border-input',
      )}
    >
      <KeepsFocus className="flex flex-col gap-2">
        {files.length > 0 ? (
          <AttachedFiles files={files} onRemove={remove} testId="compose-merkle-file" />
        ) : null}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <AddFilesButton
            label={t('merkleAddFiles')}
            onAdd={add}
            testId="compose-merkle-file-add"
          />
          <span className="min-w-48 flex-1 text-xs text-muted-foreground">
            {t('merkleFilesHint')}
          </span>
        </div>
      </KeepsFocus>
    </div>
  );
}

function TypedLeaves(): ReactElement {
  const t = useTranslations('compose');
  const text = useComposeStore((s) => s.merkleLeavesText);
  const setText = useComposeStore((s) => s.setMerkleLeavesText);
  const hashEachLine = useComposeStore((s) => s.hashEachLine);
  const setHashEachLine = useComposeStore((s) => s.setHashEachLine);
  // The record says once for all its leaves whether they are hashes of lines, and files
  // are not.
  const hasFiles = useComposeStore((s) => s.merkleFiles.length > 0);
  const count = useComposeStore(leafCount);
  const problem = useComposeStore(leavesProblem);
  return (
    <div className="flex flex-col gap-2">
      <label className="flex flex-col gap-1.5 text-sm">
        <span className="text-foreground">{t('merkleLeavesLabel')}</span>
        <Textarea
          value={text}
          onChange={(event) => setText(event.target.value)}
          rows={4}
          spellCheck={false}
          placeholder={hashEachLine ? undefined : t('merkleLeavesPlaceholder')}
          aria-invalid={problem !== null}
          data-testid="compose-merkle-leaves"
          className="resize-y font-mono text-xs"
        />
      </label>
      <p className="flex flex-wrap justify-between gap-x-3 text-xs">
        <span className="text-muted-foreground" data-testid="compose-merkle-count">
          {t('merkleLeafCount', { n: count })}
        </span>
        {problem === null ? null : (
          <span
            role="alert"
            data-testid="compose-merkle-problem"
            data-problem={problem}
            className="text-destructive-text"
          >
            {problem === 'invalid-leaves' ? t('merkleInvalid') : t('merkleTooMany')}
          </span>
        )}
      </p>
      <CheckRow
        label={t('merkleHashEachLineLabel')}
        hint={hasFiles ? t('merkleHashEachLineLocked') : t('merkleHashEachLineHint')}
        checked={hashEachLine}
        isDisabled={hasFiles}
        onChange={setHashEachLine}
        testId="compose-merkle-hash-each-line"
      />
    </div>
  );
}

// Whether the list of the leaves is stored with the record. The root is on the chain
// either way, but without the list nobody can prove that something is under it. So when it
// is not stored, the user can save it: byte for byte what would have been stored.
function ManifestChoice(): ReactElement {
  const t = useTranslations('compose');
  const isStored = useComposeStore((s) => s.merkleUploadManifest);
  const setIsStored = useComposeStore((s) => s.setMerkleUploadManifest);
  const save = useComposeStore((s) => s.saveMerkleManifest);
  const isReady = useComposeStore(
    (s) => areLeavesRead(s) && leavesProblem(s) === null && leafCount(s) > 0,
  );
  const say = useOutcome();
  const [isSaving, setIsSaving] = useState(false);

  const onSave = async (): Promise<void> => {
    setIsSaving(true);
    const saved = await save();
    setIsSaving(false);
    // Nothing was written when the user closed the dialog, and that is no failure.
    await say(
      Promise.resolve(saved !== null),
      saved?.written === true
        ? { text: t('merkleManifestSaved', { name: saved.path_basename ?? '' }) }
        : undefined,
    );
  };

  return (
    <div className="flex flex-col gap-3">
      <CheckRow
        label={t('merkleManifestLabel')}
        hint={t('merkleManifestHint')}
        checked={isStored}
        onChange={setIsStored}
        testId="compose-merkle-manifest"
      />
      {isStored ? null : (
        <>
          <Notice testId="compose-merkle-private-warning">
            {t('merkleManifestPrivateWarningBody')}
          </Notice>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void onSave()}
            disabled={isSaving || !isReady}
            data-testid="compose-merkle-manifest-save"
            className="self-start"
          >
            {t('merkleManifestSave')}
          </Button>
        </>
      )}
    </div>
  );
}

export function MerkleSection(): ReactElement {
  const t = useTranslations('compose');
  const isEnabled = useComposeStore((s) => s.merkleEnabled);
  const setIsEnabled = useComposeStore((s) => s.setMerkleEnabled);
  return (
    <div className="flex flex-col gap-3">
      <CheckRow
        label={t('merkleLabel')}
        hint={t('merkleHint')}
        checked={isEnabled}
        onChange={setIsEnabled}
        testId="compose-merkle-enabled"
      />
      {isEnabled ? (
        <div className="flex flex-col gap-4 pl-6.5">
          {/* In the order the leaves have in the record. */}
          <FileLeaves />
          <TypedLeaves />
          <ManifestChoice />
        </div>
      ) : null}
    </div>
  );
}
