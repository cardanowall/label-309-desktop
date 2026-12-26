// @vitest-environment jsdom

// The navigation with what waits in it, and the state of the gateway below it.

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string) =>
    cmd === 'list_identities' ? Promise.resolve([]) : Promise.resolve(null),
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: () => Promise.resolve(() => {}),
  once: () => Promise.resolve(() => {}),
  emit: () => Promise.resolve(),
}));

import type {
  ProviderDto_Serialize,
  SyncStatusDto_Serialize,
  VaultStatusDto_Serialize,
} from '../bindings';
import { Sidebar } from './sidebar';
import { SidebarDrawer } from './sidebar-drawer';
import { NAV_SECTIONS } from '../routes';
import { renderWithIntl } from '../test-support/intl';
import { lockedVault, NO_VAULT } from '../test-support/lock-status';
import { publicationDto } from '../test-support/publishing';
import { useInboxStore } from '../stores/inbox-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { usePublicationsStore } from '../stores/publications-store';
import { useRouteStore } from '../stores/route-store';
import { useSyncStore } from '../stores/sync';
import { useUpdateStore } from '../stores/update-store';
import { updateStatus } from '../test-support/update-status';

function renderSidebar(sidebar = <Sidebar />): void {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  renderWithIntl(<QueryClientProvider client={client}>{sidebar}</QueryClientProvider>);
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  // Reset the sync status + the inbox badge so a seeded value never leaks into a
  // later test.
  useSyncStore.setState({ status: null });
  useUpdateStore.setState({ status: null });
  useInboxStore.setState({ unreadCount: 0 });
  usePublicationsStore.setState({ unfinished: [] });
  // Reset the onboarding-source stores + the route so a seeded first-run / nav
  // never leaks into a later test.
  useLockStore.setState({ unlocked: false, vaultStatus: null });
  useProviderStore.setState({
    providers: [],
    active: null,
    balanceByAccount: {},
    hydrated: false,
  });
  useRouteStore.setState({ route: 'inbox' });
});

// A complete VaultStatusDto for seeding the onboarding source.
function vaultStatus(exists: boolean): VaultStatusDto_Serialize {
  return exists ? lockedVault('passphrase') : NO_VAULT;
}

// A complete ProviderDto so a test can seed an active provider (the footer's
// Sync-now control is enabled only when one is active).
function activeProvider(): ProviderDto_Serialize {
  return {
    id: 'p-test',
    label: 'My Gateway',
    base_url: 'https://gw.example/api/v1',
    has_key: true,
    account: 'account-1',
    is_active: true,
    created_at: '1700000000',
    probe: null,
    health: null,
  };
}

// A complete public sync-status frame with an overridable last-synced stamp.
function syncedAt(lastSyncedAt: string | null): SyncStatusDto_Serialize {
  return {
    provider_id: 'p-test',
    connectivity: 'online',
    syncing: false,
    last_synced_at: lastSyncedAt,
    tip_block_height: null,
    mirrored_count: '0',
    cycle_progress: '0',
    backfill_complete: true,
  };
}

describe('Sidebar', () => {
  it('comes when it is asked for where there is no room for it, and goes with the choice', async () => {
    renderSidebar(<SidebarDrawer />);
    const inbox = (): Element | null => document.querySelector('[data-route="inbox"]');
    expect(inbox()).toBeNull();
    // Also when the choice is the screen that is open already.
    for (const route of ['sent', 'sent']) {
      fireEvent.click(screen.getByTestId('show-navigation'));
      expect(inbox()).not.toBeNull();
      fireEvent.click(document.querySelector(`[data-route="${route}"]`)!);
      await waitFor(() => expect(inbox()).toBeNull());
      expect(useRouteStore.getState().route).toBe(route);
    }
  });

  it('says when the gateway was read last: how long ago, which grows, and the moment itself', () => {
    vi.useFakeTimers();
    const then = Math.floor(Date.now() / 1000) - 40;
    useSyncStore.setState({ status: syncedAt(String(then)) });
    renderSidebar();
    const sync = screen.getByTestId('sidebar-sync');
    expect(sync.title).toBe(new Date(then * 1000).toLocaleString('en'));
    const before = sync.textContent;
    act(() => {
      vi.advanceTimersByTime(120_000);
    });
    expect(sync.textContent).not.toBe(before);
  });

  it('says what is the matter with the connection rather than when it last worked', () => {
    useSyncStore.setState({ status: syncedAt('1700000000') });
    renderSidebar();
    const sync = screen.getByTestId('sidebar-sync');
    const said = [sync.textContent];
    for (const connectivity of ['offline', 'key_rejected', 'needs_unlock'] as const) {
      act(() => useSyncStore.setState({ status: { ...syncedAt('1700000000'), connectivity } }));
      said.push(sync.textContent);
    }
    expect(new Set(said).size).toBe(said.length);
  });

  it('renders the unread badge on the Inbox nav item, and nowhere else', () => {
    useInboxStore.setState({ unreadCount: 3 });
    renderSidebar();

    const badge = screen.getByTestId('nav-badge-inbox');
    expect(badge.getAttribute('aria-label')).toContain('3');
    expect(document.querySelector('[data-route="inbox"]')?.contains(badge)).toBe(true);
    expect(document.querySelectorAll('[data-testid^="nav-badge-"]')).toHaveLength(1);
  });

  it('counts the publications that wait for the user on the Sent nav item', () => {
    usePublicationsStore.setState({ unfinished: [publicationDto('a', { state: 'running' })] });
    renderSidebar();
    expect(screen.queryByTestId('nav-badge-sent')).toBeNull();
    act(() =>
      usePublicationsStore.setState({ unfinished: [publicationDto('a'), publicationDto('b')] }),
    );
    const badge = screen.getByTestId('nav-badge-sent');
    expect(badge.getAttribute('aria-label')).toContain('2');
    expect(document.querySelector('[data-route="sent"]')?.contains(badge)).toBe(true);
  });

  it('caps the unread badge display at 99+', () => {
    useInboxStore.setState({ unreadCount: 150 });
    renderSidebar();
    expect(screen.getByTestId('nav-badge-inbox').textContent).toBe('99+');
  });

  it('hides the unread badge when the count is zero', () => {
    useInboxStore.setState({ unreadCount: 0 });
    renderSidebar();
    expect(screen.queryByTestId('nav-badge-inbox')).toBeNull();
  });
});

describe('Sidebar grouped navigation', () => {
  it('has every screen in one of the three sections, in their order', () => {
    renderSidebar();

    const lists = screen.getAllByRole('list').map((list) => ({
      name: list.getAttribute('aria-label'),
      routes: [...list.querySelectorAll('[data-route]')].map((item) =>
        item.getAttribute('data-route'),
      ),
    }));
    expect(lists.map(({ routes }) => routes)).toEqual(
      NAV_SECTIONS.map(({ routes }) => [...routes]),
    );
    // A screen reader says which section it is in.
    expect(new Set(lists.map(({ name }) => name)).size).toBe(NAV_SECTIONS.length);
  });
});

describe('Sidebar Get-started re-entry item', () => {
  it('shows the Get-started item only while onboarding is active (hydrated + incomplete)', async () => {
    // Hydrated onboarding stores with an incomplete setup (no vault) → active.
    useLockStore.setState({ unlocked: false, vaultStatus: vaultStatus(false) });
    useProviderStore.setState({
      providers: [],
      active: null,
      balanceByAccount: {},
      hydrated: true,
    });
    renderSidebar();

    await waitFor(() => expect(screen.queryByTestId('nav-getstarted')).not.toBeNull());
    expect(screen.getByTestId('nav-note-get-started').textContent).toMatch(/\d/);
  });

  it('does not show the Get-started item before the onboarding stores hydrate', async () => {
    // Vault status not yet read + provider store not hydrated → onboarding is not
    // hydrated, so the conditional item stays hidden (no first-run flash). The
    // active/inactive completion gate itself is unit-tested in
    // use-onboarding.test.tsx.
    useLockStore.setState({ unlocked: false, vaultStatus: null });
    useProviderStore.setState({
      providers: [],
      active: null,
      balanceByAccount: {},
      hydrated: false,
    });
    renderSidebar();

    await screen.findByTestId('app-sidebar');
    expect(screen.queryByTestId('nav-getstarted')).toBeNull();
  });
});

describe('Sidebar footer actions', () => {
  it('the provider/balance line opens Settings', () => {
    renderSidebar();
    fireEvent.click(screen.getByTestId('sidebar-provider-button'));
    expect(useRouteStore.getState().route).toBe('settings');
  });

  it('reads the gateway now when asked, if there is one', () => {
    const triggerSync = vi.fn(() => Promise.resolve());
    useSyncStore.setState({ triggerSync });
    const gateway = (active: ProviderDto_Serialize | null): void =>
      act(() =>
        useProviderStore.setState({
          providers: active === null ? [] : [active],
          active,
          balanceByAccount: {},
          hydrated: true,
        }),
      );
    gateway(null);
    renderSidebar();
    const button = screen.getByTestId<HTMLButtonElement>('sidebar-sync-now');
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    expect(triggerSync).not.toHaveBeenCalled();
    gateway(activeProvider());
    fireEvent.click(button);
    expect(triggerSync).toHaveBeenCalledTimes(1);
  });
});

it('tells of a new version, and leads to where it is installed', () => {
  useUpdateStore.setState({ status: updateStatus() });
  renderSidebar();
  expect(screen.queryByTestId('sidebar-new-version')).toBeNull();
  act(() =>
    useUpdateStore.setState({
      status: updateStatus({ stage: { kind: 'found', version: '1.3.0' } }),
    }),
  );
  fireEvent.click(screen.getByTestId('sidebar-new-version'));
  expect(useRouteStore.getState()).toMatchObject({ route: 'settings', settingsSection: 'about' });
  // It says how far that one is.
  const texts = (
    [
      { kind: 'found', version: '1.3.0' },
      { kind: 'downloading', version: '1.3.0', percent: 5 },
      { kind: 'ready', version: '1.3.0' },
      { kind: 'installing', version: '1.3.0' },
    ] as const
  ).map((stage) => {
    act(() => useUpdateStore.setState({ status: updateStatus({ stage }) }));
    return screen.getByTestId('sidebar-new-version').textContent;
  });
  expect(new Set(texts).size).toBe(texts.length);
});
