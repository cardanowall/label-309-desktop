// Helpers for working with the typed command results the Rust core returns.
//
// Every command resolves to a discriminated `{ status: 'ok'; data } | { status:
// 'error'; error: IpcError }`. The renderer must branch on the stable machine
// `IpcError.code`, never on the human-readable `message` (which is for display
// only and may be reworded without notice). These helpers keep that discipline
// in one place so call sites stay terse and never reach into `error.message`
// for control flow.
//
// Naming a payload type: a type whose two directions differ on the wire is
// generated twice. `X_Serialize` is what the core sends, with every field
// present and an unset one `null`. `X_Deserialize` is what the core accepts,
// where an unset field may also be left out. Name the direction the value
// travels in. The bare `X` is the union of both, so a field read from it may be
// `undefined` even though the core never sends it that way.

import type { IpcError, IpcErrorCode } from '../bindings';

export type CommandResult<T> = { status: 'ok'; data: T } | { status: 'error'; error: IpcError };

// A command that always ends in a result. The generated bindings turn an answer of the
// core into one, but a call that never got an answer (the IPC itself broke) rejects.
// Whoever shows that something is going on until the command ends awaits it through
// this, so that a broken call ends it too.
export async function settled<T>(command: Promise<CommandResult<T>>): Promise<CommandResult<T>> {
  try {
    return await command;
  } catch (error) {
    return {
      status: 'error',
      error: { code: 'internal', message: error instanceof Error ? error.message : String(error) },
    };
  }
}

// Lets commands run one at a time, in the order they were asked for.
//
// The core works on several commands at once, so of two that write the same thing the
// first may be the last to end. Whoever lets the user write one thing twice in a row
// sends those commands through one such line, and the last choice is the one kept.
export function oneAtATime(): <T>(command: () => Promise<T>) => Promise<T> {
  let last: Promise<unknown> = Promise.resolve();
  return (command) => {
    const turn = last.then(command, command);
    last = turn;
    return turn;
  };
}

// Reads something of the core that is read again whenever it may have changed. Of two
// readings the one that began later is shown, whichever ends first. A reading ends when
// what is shown is no older than it.
export function latest<T>(
  read: () => Promise<CommandResult<T>>,
  show: (result: CommandResult<T>) => void,
): () => Promise<void> {
  let begun = 0;
  let last = Promise.resolve();
  return () => {
    const mine = (begun += 1);
    last = settled(read()).then((result) => (mine === begun ? show(result) : last));
    return last;
  };
}

// Listens to the core until the returned function is called. `begin` is called once the
// core can be heard, so that nothing it says from then on is missed.
export function listening(all: ReadonlyArray<Promise<() => void>>, begin: () => void): () => void {
  let isStopped = false;
  // What cannot be heard is no reason not to show the rest.
  void Promise.allSettled(all).then(() => {
    if (!isStopped) begin();
  });
  return () => {
    isStopped = true;
    for (const one of all) {
      one.then(
        (stop) => stop(),
        () => undefined,
      );
    }
  };
}

// Follows something of the core: `show` is called with what it is now and with
// everything the core says of it later, until the returned function is called.
export function follow<T>(
  listen: (listener: (event: { payload: T }) => void) => Promise<() => void>,
  read: () => Promise<CommandResult<T>>,
  show: (value: T) => void,
): () => void {
  let isStopped = false;
  // What the core says by itself is never older than an answer that was asked for
  // before it.
  let isTold = false;
  const heard = listen(({ payload }) => {
    if (isStopped) return;
    isTold = true;
    show(payload);
  });
  const stop = listening([heard], () => {
    void settled(read()).then((result) => {
      if (!isStopped && !isTold && isOk(result)) show(result.data);
    });
  });
  return () => {
    isStopped = true;
    stop();
  };
}

export function isOk<T>(result: CommandResult<T>): result is { status: 'ok'; data: T } {
  return result.status === 'ok';
}

export function isErr<T>(result: CommandResult<T>): result is { status: 'error'; error: IpcError } {
  return result.status === 'error';
}

// Narrow on the stable code. Use this everywhere a specific failure mode needs
// distinct handling (e.g. routing the user through unlock on `locked`) so the
// branch never depends on display text.
export function hasCode<T>(result: CommandResult<T>, code: IpcErrorCode): boolean {
  return result.status === 'error' && result.error.code === code;
}
