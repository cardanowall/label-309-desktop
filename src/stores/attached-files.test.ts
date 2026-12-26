// Files that are attached to something, many at a time, and what is found when the core
// has read them.

import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { attachFiles, type AttachedFile } from './attached-files';
import { callsOf, playCore } from '../test-support/core';
import { chosen } from '../test-support/publishing';

const HASHES = { sha256_hex: 'ab'.repeat(32), blake2b256_hex: 'cd'.repeat(32), size: '7' };

// The answers of the core that are still to come, by the number of the file.
let reads: Map<number, (answer: unknown) => void>;
let most: number;

// A list, and how often it was changed.
function newList() {
  let files: AttachedFile[] = [];
  const list = {
    changes: 0,
    files: () => files,
    change: (now: AttachedFile[]) => {
      files = now;
      list.changes += 1;
    },
    heard: [] as number[],
    onRead: (readings: ReadonlySet<number>) => list.heard.push(...readings),
  };
  return list;
}

// Let the core answer everything it is asked, the first question first.
async function readAll(answer: (id: number) => unknown = () => HASHES): Promise<void> {
  while (reads.size > 0) {
    const [[id, resolve]] = reads as unknown as [[number, (answer: unknown) => void]];
    reads.delete(id);
    resolve(answer(id));
    await new Promise((done) => setTimeout(done, 0));
  }
}

beforeEach(() => {
  reads = new Map();
  most = 0;
  playCore({
    hash_file: ({ file }: { file: number }) =>
      new Promise((resolve, reject) => {
        reads.set(file, (answer) => (answer === HASHES ? resolve(answer) : reject(answer)));
        most = Math.max(most, reads.size);
      }),
  });
});

describe('many files at a time', () => {
  it('are read a few at a time, and shown together', async () => {
    const list = newList();
    const names = Array.from({ length: 300 }, (_, at) => `${at}.bin`);
    attachFiles(names.map(chosen), list);
    expect(list.files().map(({ name }) => name)).toEqual(names);
    await readAll();
    expect(list.files().every(({ status }) => status === 'done')).toBe(true);
    expect(most).toBeLessThan(10);
    expect(list.changes).toBeLessThan(names.length / 4);
    expect(new Set(list.heard)).toEqual(new Set(list.files().map(({ reading }) => reading)));
  });

  it('are not read once they are taken out, and read once when chosen again', async () => {
    const list = newList();
    attachFiles(['a', 'b', 'c', 'd', 'e', 'f', 'g'].map(chosen), list);
    list.change(list.files().filter(({ name }) => name !== 'f'));
    attachFiles([chosen('g')], list);
    await readAll();
    const numbers = callsOf('hash_file').map((args) => (args as { file: number }).file);
    expect(numbers).not.toContain(chosen('f').id);
    expect(numbers.filter((id) => id === chosen('g').id)).toHaveLength(1);
    expect(list.files().map(({ name, status }) => `${name} ${status}`)).toEqual(
      ['a', 'b', 'c', 'd', 'e', 'g'].map((name) => `${name} done`),
    );
  });
});

describe('a file that has no hash', () => {
  it('gives its place to one of its name', async () => {
    const list = newList();
    attachFiles(['one', 'two', 'three'].map(chosen), list);
    await readAll((id) => {
      if (id === chosen('three').id) return HASHES;
      return { code: id === chosen('one').id ? 'file-changed' : 'file-unavailable', message: '' };
    });
    expect(list.files().map(({ status }) => status)).toEqual(['changed', 'error', 'done']);
    attachFiles(
      [
        { ...chosen('elsewhere'), name: 'two' },
        { ...chosen('new'), name: 'three' },
      ],
      list,
    );
    await readAll();
    expect(list.files().map(({ name, status }) => `${name} ${status}`)).toEqual([
      'one changed',
      'two done',
      'three done',
      'three done',
    ]);
  });
});
