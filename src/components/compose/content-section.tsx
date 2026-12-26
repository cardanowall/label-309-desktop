// The files a record is about. They are dropped anywhere on the form, or chosen.

import { type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { useComposeStore } from '../../stores/compose-store';
import { AddFilesButton, AttachedFiles, chooseFiles } from '../attached-files';
import { KeepsFocus } from '../keeps-focus';
import { DropButton } from '../ui/drop-button';
import { FormSection } from './form-section';

export function ContentSection({
  isHeldOver,
}: {
  // Files are held over the form.
  readonly isHeldOver: boolean;
}): ReactElement {
  const t = useTranslations('compose');
  const files = useComposeStore((s) => s.files);
  const addFiles = useComposeStore((s) => s.addFiles);
  const removeFile = useComposeStore((s) => s.removeFile);

  return (
    <FormSection heading={t('contentLegend')}>
      <KeepsFocus className="flex flex-col gap-3">
        {files.length > 0 && !isHeldOver ? (
          <>
            <AttachedFiles files={files} onRemove={removeFile} testId="compose-file" />
            <AddFilesButton label={t('addFiles')} onAdd={addFiles} testId="compose-file-add" />
          </>
        ) : (
          <DropButton
            isHeldOver={isHeldOver}
            prompt={t('dropPrompt')}
            heldOver={t('dropActive')}
            hint={t('dropHint')}
            onClick={() => void chooseFiles(addFiles)}
            testId="compose-file-add"
          />
        )}
      </KeepsFocus>
    </FormSection>
  );
}
