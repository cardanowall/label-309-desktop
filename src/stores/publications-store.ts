// Publications that are not finished: what the user confirmed and the core is publishing,
// is asking the gateway about, or waits with for the user.
//
// The core has them written down and goes on with them wherever the user is, so this is
// followed from the start of the app to its end. One that is finished is gone from here,
// and its records are in Sent.

import { create } from 'zustand';

import type {
  FileId,
  IpcErrorCode,
  PublicationDto_Serialize,
  PublishedDto_Serialize,
  PublishProgressChanged,
} from '../bindings';
import { commands, events } from '../bindings';
import { isOk, latest, listening, settled, type CommandResult } from '../lib/ipc';

type ById<T> = Readonly<Record<string, T>>;

interface PublicationsState {
  // The newest first.
  unfinished: readonly PublicationDto_Serialize[];
  // How far those are that are running.
  progress: ById<PublishProgressChanged>;
  // Those whose last cancel came too late.
  goingOn: ById<true>;
  // Why what the user asked for last was not done.
  refused: ById<IpcErrorCode>;
  // What became of those that are over: their records in Sent, or null when nothing was
  // published.
  ended: ById<readonly PublishedDto_Serialize[] | null>;

  // Follow the core until the returned function is called.
  follow: () => () => void;
  refresh: () => Promise<void>;
  // Find out what became of one that may be over by now. False when that cannot be told:
  // nobody knows then whether something of it is, or will be, published.
  learnEnd: (id: string) => Promise<boolean>;
  // Continue one that waits, for the price, on the account and after the reason that the
  // user was shown with it. Resolves when that is over. The passphrase goes to the core and
  // is kept nowhere.
  resume: (
    publication: Pick<PublicationDto_Serialize, 'id' | 'account' | 'reason'>,
    priceUsdMicros: string,
    passphrase: string | null,
  ) => Promise<void>;
  // Let the user choose files that one needs and that are not where it has them. The core
  // reads them and tells which are of it by what is in them. Resolves to how many are, or to
  // null when none was chosen or could be read.
  placeFiles: (id: string) => Promise<number | null>;
  // Stop one that is running. It ends by itself then.
  cancel: (id: string) => Promise<void>;
  // Give one up, and what was paid for it.
  giveUp: (id: string) => Promise<void>;
}

function without<T>(all: ById<T>, id: string): ById<T> {
  const { [id]: _, ...others } = all;
  return others;
}

export const usePublicationsStore = create<PublicationsState>((set, get) => {
  // Do what the user asked for, and keep why it was refused.
  const carryOut = async <T>(
    id: string,
    command: Promise<CommandResult<T>>,
  ): Promise<{ readonly data: T } | null> => {
    set(({ refused, goingOn }) => ({
      refused: without(refused, id),
      goingOn: without(goingOn, id),
    }));
    const result = await settled(command);
    if (isOk(result)) return result;
    const { code } = result.error;
    await get().learnEnd(id);
    // Why it stopped after it had gone on is written down with it. That there is no answer
    // yet is what it says of itself, and that it was cancelled the user knows.
    const left = get().unfinished.find((one) => one.id === id);
    const isKnown = code === 'cancelled' || code === 'publish-unconfirmed' || left?.reason === code;
    if (!isKnown) {
      set(({ refused }) => ({ refused: { ...refused, [id]: code } }));
    }
    return null;
  };

  const end = (id: string, records: readonly PublishedDto_Serialize[]): void =>
    set(({ ended }) => ({ ended: { ...ended, [id]: records.length > 0 ? records : null } }));

  // Resolves to whether it has ended.
  const askEnd = async (id: string): Promise<boolean> => {
    const outcome = await settled(commands.publicationOutcome(id));
    // The core has it still, though it could not list it.
    if (!isOk(outcome) || outcome.data === null) return false;
    end(id, outcome.data);
    return true;
  };

  return {
    unfinished: [],
    progress: {},
    goingOn: {},
    refused: {},
    ended: {},

    follow: () =>
      listening(
        [
          events.publicationsChanged.listen(() => void get().refresh()),
          events.publicationAnswered.listen(({ payload }) => end(payload.id, payload.records)),
          events.publishProgressChanged.listen(({ payload }) =>
            set(({ progress }) => ({ progress: { ...progress, [payload.id]: payload } })),
          ),
        ],
        () => void get().refresh(),
      ),

    refresh: latest(commands.publicationsList, (result) => {
      if (!isOk(result)) return;
      const left = new Set(result.data.map(({ id }) => id));
      const gone = get().unfinished.filter(({ id }) => !left.has(id) && !(id in get().ended));
      const running = new Set(
        result.data.filter(({ state }) => state === 'running').map(({ id }) => id),
      );
      const ofRunning = <T>(all: ById<T>): ById<T> =>
        Object.fromEntries(Object.entries(all).filter(([id]) => running.has(id)));
      set(({ progress, goingOn }) => ({
        unfinished: result.data,
        progress: ofRunning(progress),
        goingOn: ofRunning(goingOn),
      }));
      // One that ended here is told of. One that a backup has brought the end of is not.
      for (const { id } of gone) void askEnd(id);
    }),

    learnEnd: async (id) => {
      await get().refresh();
      if (isUnfinished(id) || get().ended[id] !== undefined) return true;
      return askEnd(id);
    },

    resume: async ({ id, account, reason }, price_usd_micros, passphrase) => {
      const agreed = { price_usd_micros, account, reason };
      const done = await carryOut(id, commands.publicationContinue(id, agreed, passphrase));
      if (done === null) return;
      end(id, done.data);
      await get().refresh();
    },

    placeFiles: async (id) => {
      const picked = await carryOut(id, commands.pickFiles());
      if (picked === null || picked.data.length === 0) return null;
      const read: FileId[] = [];
      for (const file of picked.data) {
        const hashed = await settled(commands.hashFile(file.id));
        if (isOk(hashed)) read.push(file.id);
        else set(({ refused }) => ({ refused: { ...refused, [id]: hashed.error.code } }));
      }
      if (read.length === 0) return null;
      const placed = await carryOut(id, commands.publicationPlaceFiles(id, read));
      if (placed === null) return null;
      await get().refresh();
      return placed.data;
    },

    cancel: async (id) => {
      const done = await carryOut(id, commands.publicationCancel(id));
      // One that is over by now needs no word about it.
      if (done?.data === false) {
        await get().refresh();
        if (get().unfinished.some((one) => one.id === id && one.state === 'running')) {
          set(({ goingOn }) => ({ goingOn: { ...goingOn, [id]: true } }));
        }
      }
    },

    giveUp: async (id) => {
      const done = await carryOut(id, commands.publicationGiveUp(id));
      if (done === null) return;
      // Some of its records may be published, or it had ended by itself. If nobody can say
      // that yet, the core goes on asking, and what it learns appears in Sent. Here it is over.
      if (!(await get().learnEnd(id)) && !isUnfinished(id)) end(id, []);
    },
  };
});

export function isUnfinished(id: string): boolean {
  return usePublicationsStore.getState().unfinished.some((one) => one.id === id);
}

// How many wait for the user.
export function selectWaiting(state: Pick<PublicationsState, 'unfinished'>): number {
  return state.unfinished.filter((one) => one.state === 'stopped').length;
}
