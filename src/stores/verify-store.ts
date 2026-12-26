// What the user checks on the Verify screen, and what was found. A check of gigabytes
// goes on, and its answer stays, while they look at something else.
//
// Nothing here is secret: it is about what others published, and names of files.

import { create } from 'zustand';

import { attachFiles, type AttachedFile, type AttachedList } from './attached-files';
import { newDownloadId, useDownloadStore } from './download-store';
import type {
  CertificateAnswerDto_Serialize,
  CertificateSourceDto,
  ChosenFileDto,
  DeploymentNetwork,
  IpcErrorCode,
} from '../bindings';
import { commands, MAX_CERTIFICATE_BYTES } from '../bindings';
import { isOk, type CommandResult } from '../lib/ipc';
import type { VerifyAnswer } from '../lib/verify-answer';

export type CertificateAnswer = CertificateAnswerDto_Serialize;

// What a check is of: a record, by its transaction, or an inclusion certificate.
export type Subject = 'record' | 'certificate';

type Course<Answer> =
  | { readonly status: 'running'; readonly downloadId: string }
  | { readonly status: 'done'; readonly answer: Answer }
  // There is no answer, which says nothing about what was to be checked.
  | { readonly status: 'failed'; readonly code: IpcErrorCode };

export type RecordCheck = Course<VerifyAnswer> & {
  readonly tx: string;
  // The network it is on, or null for that of the active gateway.
  readonly network: DeploymentNetwork | null;
  // Read from the public explorers and storages, or from the copy on this device.
  readonly online: boolean;
  // The SHA-256 of the bytes that the user had seen as this record when they asked for the
  // check, or null if they only named the transaction.
  readonly seen: string | null;
};

export type CertificateCheck = Course<CertificateAnswer> & {
  // Its file, or null for one that was pasted.
  readonly file: ChosenFileDto | null;
};

interface VerifyState {
  subject: Subject;
  setSubject: (subject: Subject) => void;
  // What is in the form: the transaction as it was typed, and where to read it from.
  tx: string;
  setTx: (tx: string) => void;
  // The network of the record that another screen had shown, until something else is typed.
  network: DeploymentNetwork | null;
  online: boolean;
  setOnline: (online: boolean) => void;
  // The certificate that was pasted, to be corrected or checked again.
  pasted: string;
  setPasted: (pasted: string) => void;
  // The running check of each kind or the last one that ended. None that was cancelled.
  record: RecordCheck | null;
  certificate: CertificateCheck | null;
  // The files of the user's own to be compared with what is checked.
  files: Readonly<Record<Subject, readonly AttachedFile[]>>;
  addFiles: (subject: Subject, chosen: readonly ChosenFileDto[]) => void;
  removeFile: (subject: Subject, id: number) => void;
  checkRecord: (tx: string, network: DeploymentNetwork | null, online: boolean) => Promise<void>;
  checkCertificate: (from: ChosenFileDto | string) => Promise<void>;
  cancel: (subject: Subject) => void;
  // Check a record that another screen shows. Whatever was compared with the last one has
  // nothing to do with it.
  showRecord: (tx: string, network: DeploymentNetwork | null, seen: string | null) => void;
}

export const useVerifyStore = create<VerifyState>((set, get) => {
  const cancel = (subject: Subject): void => {
    const check = get()[subject];
    if (check?.status !== 'running') return;
    set({ [subject]: null });
    useDownloadStore.getState().cancel(check.downloadId);
  };

  // Run a check and keep what becomes of it, unless it was cancelled or another one has
  // taken its place.
  const run = async <Answer>(
    subject: Subject,
    command: (downloadId: string) => Promise<CommandResult<Answer>>,
    keep: (course: Course<Answer>) => void,
  ): Promise<void> => {
    cancel(subject);
    const downloadId = newDownloadId();
    keep({ status: 'running', downloadId });
    const result = await useDownloadStore.getState().run(downloadId, command);
    const now = get()[subject];
    if (now?.status !== 'running' || now.downloadId !== downloadId) return;
    keep(
      isOk(result)
        ? { status: 'done', answer: result.data }
        : { status: 'failed', code: result.error.code },
    );
  };

  // An answer says what it is about, and stays. That there was none is said of the form,
  // so it goes when that is about something else.
  const change = (form: Partial<Pick<VerifyState, 'tx' | 'network' | 'online'>>): void =>
    set(({ record }) => ({ ...form, record: record?.status === 'failed' ? null : record }));

  const listOf = (subject: Subject): AttachedList => ({
    files: () => get().files[subject],
    change: (files) => set((now) => ({ files: { ...now.files, [subject]: files } })),
  });
  const lists = { record: listOf('record'), certificate: listOf('certificate') };

  // The files may have changed since they were read, and what is found is said of them as
  // they are.
  const readAgain = (subject: Subject): void => {
    const { files, addFiles } = get();
    addFiles(subject, files[subject]);
  };

  const checkRecord = (of: Pick<RecordCheck, 'tx' | 'network' | 'online' | 'seen'>) => {
    readAgain('record');
    return run(
      'record',
      (downloadId) => commands.verifyRecord(downloadId, of.tx, of.network, of.online),
      (course) => set({ record: { ...course, ...of } }),
    );
  };

  return {
    subject: 'record',
    setSubject: (subject) => set({ subject }),
    tx: '',
    setTx: (tx) => change({ tx, network: null }),
    network: null,
    online: true,
    setOnline: (online) => change({ online }),
    pasted: '',
    setPasted: (pasted) => set({ pasted }),
    record: null,
    certificate: null,
    files: { record: [], certificate: [] },

    addFiles: (subject, chosen) => attachFiles(chosen, lists[subject]),
    removeFile: (subject, id) =>
      set(({ files }) => ({
        files: { ...files, [subject]: files[subject].filter((file) => file.id !== id) },
      })),

    checkRecord: (tx, network, online) => {
      const { record } = get();
      const isSame = record?.tx === tx && record.network === network;
      return checkRecord({ tx, network, online, seen: isSame ? record.seen : null });
    },
    checkCertificate: (from) => {
      readAgain('certificate');
      const isText = typeof from === 'string';
      const file = isText ? null : from;
      if (isText && from.length > MAX_CERTIFICATE_BYTES) {
        // The core would say so too, after it had all of it.
        cancel('certificate');
        set({ certificate: { status: 'failed', code: 'invalid-params', file } });
        return Promise.resolve();
      }
      const source: CertificateSourceDto = isText ? { text: from } : { file: from.id };
      return run(
        'certificate',
        (downloadId) => commands.checkCertificate(downloadId, source),
        (course) => set({ certificate: { ...course, file } }),
      );
    },
    cancel,

    showRecord: (tx, network, seen) => {
      set(({ files }) => ({
        subject: 'record',
        tx,
        network,
        online: true,
        files: { ...files, record: [] },
      }));
      void checkRecord({ tx, network, online: true, seen });
    },
  };
});
