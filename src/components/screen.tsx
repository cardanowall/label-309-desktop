// Route → surface dispatcher. Every navigable surface now renders its own real
// view, each owning its own frame (list-detail or single-pane) and its own lock
// handling. There is no longer a generic empty-placeholder path: the IA shell is
// fully filled in.
//
// Lock posture: every surface is public-by-construction at the route level
// (`requiresUnlock: false`) — the sensitive ACTIONS inside a surface (publish,
// open/decrypt, set provider key, the identity mutations) self-gate behind an
// unlocked session + a native confirmation in the command layer and the view's
// own affordance. So a surface stays usable while locked (e.g. the composer can
// build a draft, the Sent list shows public lifecycle) rather than being swapped
// out wholesale.

import { type ReactElement } from 'react';

import { ComposeView } from './compose-view';
import { ContactsView } from './contacts-view';
import { DraftsView } from './drafts-view';
import { ExplorerView } from './explorer-view';
import { GetStartedView } from './get-started-view';
import { IdentitiesView } from './identities-view';
import { InboxView } from './inbox-view';
import { SentView } from './sent-view';
import { SettingsView } from './settings-view';
import { VerifyView } from './verify-view';
import { type Route } from '../routes';

export function Screen({ route }: { readonly route: Route }): ReactElement {
  switch (route) {
    case 'inbox':
      return <InboxView />;
    case 'sent':
      return <SentView />;
    case 'drafts':
      return <DraftsView />;
    case 'explorer':
      return <ExplorerView />;
    case 'identities':
      return <IdentitiesView />;
    case 'contacts':
      return <ContactsView />;
    case 'settings':
      return <SettingsView />;
    case 'compose':
      return <ComposeView />;
    case 'verify':
      return <VerifyView />;
    case 'get-started':
      return <GetStartedView />;
  }
}
