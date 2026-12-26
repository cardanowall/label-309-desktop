// The app's navigable surfaces. This is a desktop window, so "routes" are pure
// in-memory UI state (see the route store) — there is no browser URL and no
// history navigation, which the renderer's same-origin nav guard would block.
//
// Each entry pairs a stable id with its sidebar icon and whether the surface is
// gated behind an unlocked session. The labels themselves are NOT stored here:
// copy is a later-stage / i18n concern, so screens source their own strings.
// This module owns structure only.

import {
  Compass,
  FileText,
  Inbox,
  PencilLine,
  Search,
  Send,
  Settings,
  ShieldCheck,
  UserCircle2,
  Users,
  type LucideIcon,
} from 'lucide-react';

// The sidebar nav is grouped under three section headers. This is the single
// ordering source of truth: the flat folder list, the sidebar render, and the
// section headers all derive from it. The Compose CTA and the first-run
// "Get started" entry are NOT sections — Compose is the primary action above the
// groups and Get started is a conditional re-entry item — so they live outside
// NAV_SECTIONS.
export const NAV_SECTIONS = [
  { id: 'mail', routes: ['inbox', 'sent', 'drafts'] },
  { id: 'explore', routes: ['explorer', 'verify'] },
  { id: 'manage', routes: ['identities', 'contacts', 'settings'] },
] as const;

// A section's stable id (used to look up its header label + tie its <ul> to the
// header via aria-labelledby).
export type NavSectionId = (typeof NAV_SECTIONS)[number]['id'];

// A folder route is any route named in a nav section. Verify now lives in the
// Explore group rather than being appended after the folder list.
export type FolderRoute = (typeof NAV_SECTIONS)[number]['routes'][number];

// The flat folder list, in display order, DERIVED from the sections so the two
// can never drift.
export const FOLDER_ROUTES: readonly FolderRoute[] = NAV_SECTIONS.flatMap(
  (section) => section.routes,
);

// The compose surface is the sidebar's primary CTA; get-started is the first-run
// guided checklist surface (reached automatically on a brand-new install and via
// a conditional sidebar re-entry item). Neither is a permanent folder. Together
// with the folders they form the full route union.
export type Route = FolderRoute | 'compose' | 'get-started';

export const DEFAULT_ROUTE: Route = 'inbox';

// The parts of the settings, in the order they are listed in.
export const SETTINGS_SECTIONS = ['general', 'gateways', 'security', 'data', 'about'] as const;
export type SettingsSection = (typeof SETTINGS_SECTIONS)[number];

interface RouteMeta {
  readonly icon: LucideIcon;
  // Surfaces that read or act on decrypted identity material are gated behind an
  // unlocked session. Public-by-construction surfaces (the global record
  // Explorer, the standalone Verify, and the Inbox read-model) are usable while
  // locked: the Inbox shows the persisted match rows the background scan already
  // found — no secret is needed to render them — and only the scan indicator
  // goes idle until the next unlock drives the trial-decrypt engine.
  readonly requiresUnlock: boolean;
}

export const ROUTE_META: Record<Route, RouteMeta> = {
  inbox: { icon: Inbox, requiresUnlock: false },
  // The composer, Drafts, and the minimal Sent surface are usable while locked:
  // the composer builds records and saves drafts without the session (only the
  // publish ACTION is unlock-gated, enforced in the command + the composer's own
  // affordance, so a stale quote never forces a re-unlock); Drafts holds typed
  // composer state (no secrets); Sent shows public on-chain lifecycle. They
  // render their own surface in both lock states rather than the LockedGate.
  sent: { icon: Send, requiresUnlock: false },
  drafts: { icon: FileText, requiresUnlock: false },
  explorer: { icon: Search, requiresUnlock: false },
  verify: { icon: ShieldCheck, requiresUnlock: false },
  identities: { icon: UserCircle2, requiresUnlock: false },
  contacts: { icon: Users, requiresUnlock: false },
  settings: { icon: Settings, requiresUnlock: false },
  compose: { icon: PencilLine, requiresUnlock: false },
  // The first-run checklist: a guided home for a brand-new install. It reuses the
  // create-vault / generate-identity / add-provider surfaces, so it never gates
  // itself behind unlock.
  'get-started': { icon: Compass, requiresUnlock: false },
};
