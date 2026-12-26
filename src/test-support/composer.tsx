// The composer with everything a publish needs around it: an identity, an open vault and
// a gateway with a key. The core answers as in `test-support/core`.

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { expect } from 'vitest';

import type { IdentityProjection } from '../bindings';
import { ComposeView } from '../components/compose-view';
import { useComposeStore } from '../stores/compose-store';
import { useContactsStore } from '../stores/contacts-store';
import { useLockStore } from '../stores/lock-store';
import { useProviderStore } from '../stores/provider';
import { usePublicationsStore } from '../stores/publications-store';
import { answer, playCore } from './core';
import { offerDto, publishedDto } from './publishing';
import { openScreen } from './screen';

export const IDENTITY: IdentityProjection = {
  identity_id: '11111111-1111-4111-8111-111111111111',
  ed25519_pub: '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
  x25519_pub: 'aa'.repeat(32),
  xwing_pub: 'bb'.repeat(1216),
  fingerprint: '3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c',
  age_recipient: 'age1ownclassical',
  age1pqc_recipient: 'age1pqc1ownhybrid',
  archived: false,
  created_at: '2026-01-01T00:00:00Z',
};

export const PROVIDER = {
  id: 'p-1',
  label: 'Gateway',
  base_url: 'https://gw.example/api/v1',
  has_key: true,
  account: 'account-1',
  is_active: true,
  created_at: '2026-01-01T00:00:00Z',
  probe: null,
  health: null,
};

// Start a test with an empty composer, for which nothing stands in the way of a publish.
export function resetComposer(): void {
  // A composer that is publishing is not reset.
  useComposeStore.setState({ publishInFlight: false, draftSaveInFlight: false });
  useComposeStore.getState().reset();
  useComposeStore.setState({ drafts: [], sentByPoeId: {}, setAside: null });
  usePublicationsStore.setState({
    unfinished: [],
    progress: {},
    goingOn: {},
    refused: {},
    ended: {},
  });
  useContactsStore.setState(useContactsStore.getInitialState());
  useLockStore.setState({ unlocked: true, identityCount: 1, hydrated: true });
  useProviderStore.setState({
    providers: [PROVIDER],
    active: PROVIDER,
    balanceByAccount: {},
    hydrated: true,
  });
  let offers = 0;
  playCore();
  answer({
    list_identities: () => [IDENTITY],
    list_identities_labeled: () => [],
    list_contacts: () => [],
    list_providers: () => [PROVIDER],
    get_balance: () => ({ account: PROVIDER.account, balance_usd_micros: '5000000' }),
    draft_list: () => [],
    publication_outcome: () => [],
    publications_list: () => [],
    hash_file: () => ({ sha256_hex: 'a'.repeat(64), blake2b256_hex: 'b'.repeat(64), size: '1' }),
    quote_request: ({ records }: { records: unknown[] }) =>
      offerDto(
        `offer-${(offers += 1)}`,
        records.map(() => '120000'),
      ),
    publish_submit: () => [publishedDto('poe-1')],
  });
}

export function renderComposer(): { unmount: () => void } {
  return openScreen(<ComposeView />);
}

// The button, once a publish is possible.
export async function publishable(): Promise<HTMLButtonElement> {
  await waitFor(
    () => expect(screen.getByTestId<HTMLButtonElement>('compose-publish').disabled).toBe(false),
    { timeout: 3000 },
  );
  return screen.getByTestId<HTMLButtonElement>('compose-publish');
}

// Publish what is composed, as the user does.
export async function publish(): Promise<void> {
  fireEvent.click(await publishable());
  fireEvent.click(await screen.findByTestId('compose-confirm-publish'));
}
