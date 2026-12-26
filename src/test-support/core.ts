// The core as a test plays it: a table of what the commands answer, and the events the
// test lets it say. A test file puts it in place of Tauri with
//
//   vi.mock('@tauri-apps/api/core', async () => (await import('../test-support/core')).invoking);
//   vi.mock('@tauri-apps/api/event', async () => (await import('../test-support/core')).listening);

import { NO_VAULT } from './lock-status';

type Answer = (args: never) => unknown;
type Listener = (event: { payload: unknown }) => void;

let answers: Record<string, Answer> = {};
let calls: Array<{ readonly command: string; readonly args: unknown }> = [];
const listeners = new Map<string, Set<Listener>>();

export const invoking = {
  invoke: async (command: string, args?: unknown): Promise<unknown> => {
    calls.push({ command, args });
    return (await answers[command]?.(args as never)) ?? null;
  },
};

export const listening = {
  listen: (event: string, listener: Listener) => {
    const all = listeners.get(event) ?? new Set();
    listeners.set(event, all.add(listener));
    return Promise.resolve(() => all.delete(listener));
  },
};

// Start a test with a core that has no vault, and that answers `null` to every other
// command that is not in `table`. An answer that throws is the error of the command.
export function playCore(table: Record<string, Answer> = {}): void {
  answers = { vault_status: () => NO_VAULT, ...table };
  calls = [];
  listeners.clear();
}

// Answer these commands so from now on.
export function answer(table: Record<string, Answer>): void {
  answers = { ...answers, ...table };
}

// What `command` was called with, the first call first.
export function callsOf(command: string): unknown[] {
  return calls.filter((call) => call.command === command).map((call) => call.args);
}

// Let the core say something.
export function say(event: string, payload: unknown = {}): void {
  for (const listener of listeners.get(event) ?? []) listener({ payload });
}

// How many listeners the core has for `event`, or for all of its events.
export function listenerCount(event?: string): number {
  if (event !== undefined) return listeners.get(event)?.size ?? 0;
  return [...listeners.values()].reduce((count, all) => count + all.size, 0);
}

// The events the core has listeners for.
export function heardEvents(): string[] {
  return [...listeners].filter(([, all]) => all.size > 0).map(([event]) => event);
}

// An answer that the test gives itself, when it wants to.
export function deferred<T>(): {
  promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason: unknown) => void;
} {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}
