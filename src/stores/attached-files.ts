// Files the user attached to something. The core reads each for its hashes, which takes
// a while for a large one, and there can be thousands of them.

import type { ChosenFileDto } from '../bindings';
import { commands } from '../bindings';
import { isOk, settled } from '../lib/ipc';

// Whether the core has read a file yet, or could not: it is not there any more or may not be
// read, or it was changed meanwhile.
export type FileHashStatus = 'hashing' | 'done' | 'error' | 'changed';

export interface AttachedFile extends ChosenFileDto {
  readonly status: FileHashStatus;
  // Bytes (decimal: a multi-GB file exceeds a JS exact integer), 0 until it was read.
  readonly size: string;
  readonly sha256Hex: string | null;
  readonly blake2b256Hex: string | null;
  // Which reading of the file this is. One that is chosen again is read again.
  readonly reading: number;
}

// Where attached files are kept.
export interface AttachedList {
  readonly files: () => readonly AttachedFile[];
  readonly change: (files: AttachedFile[]) => void;
  // Hears of those that were read, by their numbers.
  readonly onRead?: (readings: ReadonlySet<number>) => void;
}

// Whether a file has no hash, and will not get one by itself.
export function isNotRead({ status }: Pick<AttachedFile, 'status'>): boolean {
  return status === 'error' || status === 'changed';
}

// How many files are read at a time. The core has other things to do as well.
const AT_A_TIME = 4;

// What was found is shown as often as this while there is more to read: each time costs as
// much as the list is long.
const SHOWN_EVERY_MS = 100;

type Found = Pick<AttachedFile, 'status'> &
  Partial<Pick<AttachedFile, 'size' | 'sha256Hex' | 'blake2b256Hex'>>;

let readings = 0;
let running = 0;
const waiting: { readonly file: AttachedFile; readonly list: AttachedList }[] = [];
const found = new Map<AttachedList, Map<number, Found>>();
let toShow: ReturnType<typeof setTimeout> | null = null;

// The readings in a list, for as long as nothing changes in it: every file that waits asks.
const inList = new WeakMap<readonly AttachedFile[], ReadonlySet<number>>();

function isInList({ reading }: AttachedFile, list: AttachedList): boolean {
  const files = list.files();
  const there = inList.get(files) ?? new Set(files.map((file) => file.reading));
  inList.set(files, there);
  return there.has(reading);
}

// Put files into a list, and have each read. One that is in the list already is read again
// in its place, and one that has the name of one there that has no hash takes the place of
// that.
export function attachFiles(chosen: readonly ChosenFileDto[], list: AttachedList): void {
  const files = [...list.files()];
  const places = new Map(files.map((file, place) => [file.id, place]));
  const notRead = new Map(
    files.flatMap((file, place) => (isNotRead(file) ? [[file.name, place] as const] : [])),
  );
  for (const file of chosen) {
    const attached: AttachedFile = {
      ...file,
      status: 'hashing',
      size: '0',
      sha256Hex: null,
      blake2b256Hex: null,
      reading: (readings += 1),
    };
    const place = places.get(file.id) ?? notRead.get(file.name) ?? files.length;
    files[place] = attached;
    places.set(file.id, place);
    if (notRead.get(file.name) === place) notRead.delete(file.name);
    waiting.push({ file: attached, list });
  }
  list.change(files);
  readNext();
}

function readNext(): void {
  while (running < AT_A_TIME) {
    const next = waiting.shift();
    if (next === undefined) return;
    const { file, list } = next;
    // The user may have removed it, or chosen it once more.
    if (!isInList(file, list)) continue;
    running += 1;
    void settled(commands.hashFile(file.id)).then((result) => {
      running -= 1;
      const ofList = found.get(list) ?? new Map<number, Found>();
      found.set(list, ofList);
      ofList.set(
        file.reading,
        isOk(result)
          ? {
              status: 'done',
              size: result.data.size,
              sha256Hex: result.data.sha256_hex,
              blake2b256Hex: result.data.blake2b256_hex,
            }
          : { status: result.error.code === 'file-changed' ? 'changed' : 'error' },
      );
      readNext();
      if (running === 0) show();
      else toShow ??= setTimeout(show, SHOWN_EVERY_MS);
    });
  }
}

function show(): void {
  if (toShow !== null) clearTimeout(toShow);
  toShow = null;
  const news = [...found];
  found.clear();
  for (const [list, ofList] of news) {
    list.change(list.files().map((file) => ({ ...file, ...ofList.get(file.reading) })));
    list.onRead?.(new Set(ofList.keys()));
  }
}
