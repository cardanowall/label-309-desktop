// The screen that checks what others published: a record by its transaction, or an
// inclusion certificate. It trusts nobody, has no keys and decrypts nothing.
//
// Files are dropped anywhere on it. With a record they are compared with it. With a
// certificate the first one is the certificate, and those to compare have a place of
// their own.

import { useCallback, type ReactElement } from 'react';
import { useTranslations } from 'use-intl';

import { SinglePaneFrame } from './list-detail-frame';
import { SegmentedControl, SegmentedControlItem } from './ui/segmented-control';
import { CertificateCheck } from './verify/certificate-check';
import { RecordCheck } from './verify/record-check';
import type { ChosenFileDto } from '../bindings';
import { useDropZone } from '../lib/use-drop-zone';
import { useVerifyStore, type Subject } from '../stores/verify-store';

function SubjectSwitch(): ReactElement {
  const t = useTranslations('verify');
  const subject = useVerifyStore((s) => s.subject);
  const setSubject = useVerifyStore((s) => s.setSubject);
  return (
    <SegmentedControl
      value={subject}
      onValueChange={(value) => setSubject(value as Subject)}
      aria-label={t('subjectLabel')}
      className="w-auto"
    >
      <SegmentedControlItem value="record" data-testid="verify-subject-record" className="px-4">
        {t('subjectRecord')}
      </SegmentedControlItem>
      <SegmentedControlItem
        value="certificate"
        data-testid="verify-subject-certificate"
        className="px-4"
      >
        {t('subjectCertificate')}
      </SegmentedControlItem>
    </SegmentedControl>
  );
}

export function VerifyView(): ReactElement {
  const t = useTranslations('verify');
  const subject = useVerifyStore((s) => s.subject);
  const onDrop = useCallback((files: ChosenFileDto[]): void => {
    const store = useVerifyStore.getState();
    const [first] = files;
    if (store.subject === 'record') store.addFiles('record', files);
    else if (first !== undefined) void store.checkCertificate(first);
  }, []);
  const { zone, dragging } = useDropZone<HTMLDivElement>(onDrop);
  return (
    <SinglePaneFrame ariaLabel={t('title')} tools={<SubjectSwitch />}>
      <div {...zone} className="flex min-h-full flex-col">
        <div className="mx-auto flex w-full max-w-3xl flex-col gap-6 px-6 py-5">
          <p className="max-w-prose text-sm text-muted-foreground">{t('intro', { subject })}</p>
          {subject === 'record' ? (
            <RecordCheck isHeldOver={dragging} />
          ) : (
            <CertificateCheck isHeldOver={dragging} />
          )}
        </div>
      </div>
    </SinglePaneFrame>
  );
}
