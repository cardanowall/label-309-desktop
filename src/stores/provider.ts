// Provider store. A thin wrapper over the generated provider command + event
// surface — it consumes only `commands`/`events` and the generated DTO types, so
// the renderer never speaks HTTP and never sees a key.
//
// The store mirrors the lock-store discipline: it subscribes to the provider
// events (balance + probe) BEFORE seeding from a one-shot list read, so a change
// emitted during the read is never lost. No secret ever reaches it — a provider's
// only key signal is the boolean `has_key`, and the live balance is the raw
// gateway decimal string (never a float, never arrears-adjusted).

import { create } from 'zustand';

import type {
  AddProviderInput,
  BalanceSnapshot,
  ProbeReport_Serialize,
  ProviderDto_Serialize,
  SecretInput,
} from '../bindings';
import { commands, events } from '../bindings';
import type { CommandResult } from '../lib/ipc';
import { isOk, listening, oneAtATime, settled } from '../lib/ipc';
import { onChange } from './changes-store';
import { useLockStore } from './lock-store';

interface ProviderState {
  // Every saved provider, newest first.
  providers: ProviderDto_Serialize[];
  // The active provider, if one is set.
  active: ProviderDto_Serialize | null;
  // The latest balance of each account (`ProviderDto.account`), the raw decimal string of
  // the gateway, never parsed into a number. A gateway with another key is another
  // account, so what is still on its way for the old one is not taken for the new one's.
  balanceByAccount: Readonly<Record<string, string>>;
  // True once the initial list read has resolved.
  hydrated: boolean;
  // Whether the last attempt at that read has failed. It is repeated until one succeeds.
  isUnreadable: boolean;

  // Read the providers, and follow the core until the returned function is called.
  follow: () => () => void;
  // Re-read the provider list and the active provider from the core.
  refresh: () => Promise<void>;
  // Add a key-less provider (auto-activates the first). The key is set separately
  // via `setProviderKey`. Refreshes the list on success.
  addProvider: (input: AddProviderInput) => Promise<CommandResult<ProviderDto_Serialize>>;
  // Update a provider's label / base URL (never the key). Refreshes the list on
  // success.
  updateProvider: (
    id: string,
    input: AddProviderInput,
  ) => Promise<CommandResult<ProviderDto_Serialize>>;
  // Delete a provider (its keychain key + row). Sensitive: the core fires a
  // native confirmation. Refreshes the list on success.
  deleteProvider: (id: string) => Promise<CommandResult<null>>;
  // Store (set or rotate) a provider's API key. Sensitive + unlock-gated: the key
  // arrives as a SecretInput and is never returned. Refreshes the list on success.
  setProviderKey: (id: string, key: SecretInput) => Promise<CommandResult<ProviderDto_Serialize>>;
  // Clear a provider's stored key. Sensitive + unlock-gated. Refreshes the list
  // on success.
  clearProviderKey: (id: string) => Promise<CommandResult<ProviderDto_Serialize>>;
  // Make a provider the sole active one.
  setActive: (id: string) => Promise<CommandResult<ProviderDto_Serialize>>;
  // Run the conformance probe against a provider.
  probe: (id: string) => Promise<CommandResult<ProbeReport_Serialize>>;
  // Read a provider's balance once (the live stream pushes updates separately).
  getBalance: (id: string) => Promise<CommandResult<BalanceSnapshot>>;
}

// A monotonic generation bumped on every refresh: a refresh applies its reads
// only if it is still the freshest, so two refreshes racing (a probe event, a
// mutation's refresh, the initial seed) can never apply out of order and leave
// the panel on a stale provider/active snapshot. Module-scoped (a single store
// instance) so a bump never triggers a re-render.
let refreshGeneration = 0;

// The news of balances in their order: when each was asked for, or told by the core of its
// own accord. Of an account, one that is older than the one that is shown is no news.
let balances = 0;
const shownBalances = new Map<string, number>();
function isNews(account: string, order: number): boolean {
  if ((shownBalances.get(account) ?? 0) > order) return false;
  shownBalances.set(account, order);
  return true;
}

const write = oneAtATime();

const READ_AGAIN_AFTER_MS = 3000;
let nextRead: ReturnType<typeof setTimeout> | undefined;

export const useProviderStore = create<ProviderState>((set, get) => ({
  providers: [],
  active: null,
  balanceByAccount: {},
  hydrated: false,
  isUnreadable: false,

  refresh: async () => {
    clearTimeout(nextRead);
    const captured = (refreshGeneration += 1);
    const list = await settled(commands.listProviders());
    // A newer refresh started while this one's read was in flight; drop it so a
    // slow read cannot clobber fresher provider state.
    if (captured !== refreshGeneration) {
      return;
    }
    if (isOk(list)) {
      const active = list.data.find((one) => one.is_active) ?? null;
      set({ providers: list.data, active, hydrated: true, isUnreadable: false });
    } else if (!get().hydrated) {
      // Nothing begins without them, and nobody else would ask for them again.
      set({ isUnreadable: true });
      nextRead = setTimeout(() => void get().refresh(), READ_AGAIN_AFTER_MS);
    }
  },

  addProvider: async (input: AddProviderInput) => {
    const result = await write(() => settled(commands.addProvider(input)));
    if (isOk(result)) {
      // Adding the first provider auto-activates it core-side; refresh so both the
      // list and the active pointer reflect that without a second round-trip.
      void get().refresh();
    }
    return result;
  },

  updateProvider: async (id: string, input: AddProviderInput) => {
    const result = await write(() => settled(commands.updateProvider(id, input)));
    if (isOk(result)) {
      void get().refresh();
    }
    return result;
  },

  deleteProvider: async (id: string) => {
    const result = await write(() => settled(commands.deleteProvider(id)));
    if (isOk(result)) {
      void get().refresh();
    }
    return result;
  },

  setProviderKey: async (id: string, key: SecretInput) => {
    const result = await write(() => settled(commands.setProviderKey(id, key)));
    if (isOk(result)) {
      // A key change flips `has_key` (and may start the balance stream); refresh
      // so the panel reflects the new key state.
      void get().refresh();
    }
    return result;
  },

  clearProviderKey: async (id: string) => {
    const result = await write(() => settled(commands.clearProviderKey(id)));
    if (isOk(result)) {
      void get().refresh();
    }
    return result;
  },

  setActive: async (id: string) => {
    const result = await write(() => settled(commands.setActiveProvider(id)));
    if (isOk(result)) {
      void get().refresh();
    }
    return result;
  },

  probe: async (id: string) => {
    const result = await settled(commands.probeProvider(id));
    if (isOk(result)) {
      void get().refresh();
    }
    return result;
  },

  getBalance: async (id: string) => {
    const asked = (balances += 1);
    const { locks } = useLockStore.getState();
    const result = await settled(commands.getBalance(id));
    if (isOk(result)) {
      const { account, balance_usd_micros } = result.data;
      if (useLockStore.getState().locks !== locks || !isNews(account, asked)) return result;
      set((state) => ({
        balanceByAccount: { ...state.balanceByAccount, [account]: balance_usd_micros },
      }));
    }
    return result;
  },

  follow: () => {
    const stop = listening(
      [
        events.providerBalanceChanged.listen(({ payload: { account, balance_usd_micros } }) => {
          isNews(account, (balances += 1));
          set((state) => ({
            balanceByAccount: { ...state.balanceByAccount, [account]: balance_usd_micros },
          }));
        }),
        // A probe finished and was persisted; re-read so the badge reflects it.
        events.providerProbeChanged.listen(() => void get().refresh()),
      ],
      () => void get().refresh(),
    );
    // It may be a gateway that now has another network.
    const stopFeed = onChange(['feed'], () => void get().refresh());
    return () => {
      stop();
      stopFeed();
      clearTimeout(nextRead);
    };
  },
}));

// What an account holds is read with the key, so it is no more to be seen while the vault is
// locked than the key is.
useLockStore.subscribe((now, before) => {
  if (now.locks !== before.locks) useProviderStore.setState({ balanceByAccount: {} });
});

// The balance of what a gateway leads to now, or null while it is not known.
export function balanceOf(
  { balanceByAccount }: Pick<ProviderState, 'balanceByAccount'>,
  provider: ProviderDto_Serialize | null,
): string | null {
  return provider === null ? null : (balanceByAccount[provider.account] ?? null);
}

// The balance of the gateway that is chosen.
export function selectBalance(state: ProviderState): string | null {
  return balanceOf(state, state.active);
}
