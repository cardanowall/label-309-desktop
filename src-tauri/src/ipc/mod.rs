//! The typed command + event catalogue exposed to the webview.
//!
//! This is the audited IPC surface. The webview can only ask the core to perform
//! one of the named commands here; it can never reach into core memory. Two hard
//! rules the surface upholds:
//!
//! 1. **No command returns secret bytes, but for the two that show a seed.**
//!    `reveal_seed` and `reveal_candidate_seed` exist so that the user can write the
//!    seed down; every other command returns only what may be public or was opened for
//!    the user to read. The types that hold secrets ([`crate::secret`],
//!    [`crate::state::UnlockedSession`]) are deliberately not
//!    `Serialize`/`specta::Type`, so a command that tried to return one would not
//!    compile.
//! 2. **Every command declares its lock-state and sensitive-op metadata.** The
//!    [`CommandSpec`] table records, for each command, whether it
//!    `requires_unlock` and whether it is a `sensitive` operation needing native
//!    confirmation. The lock gate is enforced from this table at a single
//!    pre-dispatch point ([`enforce::guarded_invoke_handler`]); the completeness
//!    test below proves no command can ship without an entry.

pub mod commands;
pub mod enforce;
pub mod error;
pub mod events;
pub mod paging;

/// Per-command IPC metadata: its registered name plus the two gate flags.
///
/// `requires_unlock` is enforced before dispatch by
/// [`enforce::guarded_invoke_handler`]. `sensitive` records that the command must
/// obtain native confirmation ([`enforce::confirm_sensitive`]) in its body before
/// performing the operation. Both are declared here so the surface's security
/// posture is described in one auditable table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandSpec {
    /// The command's registered name (the snake_case name the webview invokes,
    /// matching `tauri::ipc::InvokeMessage::command`).
    pub name: &'static str,
    /// Whether an unlocked session is required for this command to run.
    pub requires_unlock: bool,
    /// Whether this is a sensitive operation that must obtain native
    /// confirmation before acting.
    pub sensitive: bool,
}

/// The complete catalogue: every command with its lock-state and sensitive
/// metadata. The completeness test cross-checks this against the actual set of
/// registered commands (read from the generated bindings), so a command cannot
/// be added to the handler without also being declared here.
pub fn catalogue() -> &'static [CommandSpec] {
    // The full command surface with its lock-state and sensitive-op metadata. A
    // sensitive command that touches identity/session material always also
    // requires unlock; the sensitive-but-not-unlock-gated commands are the
    // gateway-credential ops (`set_provider_key`, `clear_provider_key`,
    // `delete_provider` — the gateway key is independent of identity) and the
    // save of an open item (`save_opened_item` — a lock closes every item, so there
    // is nothing it could save), the ways out when the vault does not open, and the
    // archive of the user's data (`save_archive`, `import_archive`, which look at the
    // vault themselves for what is secret in it), enforced by `sensitive_commands_require_unlock`. `list_identities` is locked-OK
    // because it serves only what is public of the identities.
    &[
        CommandSpec {
            name: "startup_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "startup_retry",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "startup_use_copy",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "startup_use_new_database",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "startup_show_data_folder",
            requires_unlock: false,
            sensitive: false,
        },
        // New versions of the app. What is installed is checked against a key that is
        // part of the app, so none of these trusts the window with anything.
        CommandSpec {
            name: "update_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "update_check",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "update_download",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "update_install",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_update_channel",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_updates_automatically",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "open_releases_page",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "app_version",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "lock_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "lock",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "get_theme",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_theme",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "get_locale",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_locale",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "get_notification_tier",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_notification_tier",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "get_cache_size",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "clear_cache",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "vault_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "create_vault",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "unlock_passphrase",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "unlock_keychain",
            requires_unlock: false,
            sensitive: false,
        },
        // The startup silent keychain unlock. It runs while locked (it is the path
        // that unlocks), returns only the public status/no-op DTO, and shows no
        // native dialog — so it is neither unlock-gated nor sensitive.
        CommandSpec {
            name: "auto_unlock",
            requires_unlock: false,
            sensitive: false,
        },
        // Whether the keychain lets the app have the keys of the gateways, and the wish to
        // be asked for it once more. The answer of the user goes to the system, and what is in
        // the keychain stays in the core.
        CommandSpec {
            name: "keys_withheld",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "ask_keychain_again",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "change_vault_protection",
            requires_unlock: true,
            sensitive: true,
        },
        // The two ways out when the vault does not open. They need no unlock, for they
        // are what one does without it. Neither gives anything secret away or deletes
        // anything.
        // Writes what is open already, as every change of an identity does.
        CommandSpec {
            name: "settle_vault",
            requires_unlock: true,
            sensitive: false,
        },
        CommandSpec {
            name: "accept_refused_vault",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "set_vault_aside",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "list_identities",
            requires_unlock: false,
            sensitive: false,
        },
        // The create-identity ceremony's preview step: CSPRNG a candidate seed in
        // the in-core registry and return only its public projection + an opaque
        // handle. Requires unlock (it commits into the unlocked vault); NOT
        // sensitive — generating/regenerating a preview spends nothing, writes
        // nothing, and persists nothing, so it shows no native dialog.
        CommandSpec {
            name: "preview_candidate_identity",
            requires_unlock: true,
            sensitive: false,
        },
        // The ceremony's seed-backup step: reveal the candidate seed's bech32
        // string for copy/download. The SECOND deliberate seed-to-webview path
        // (with `reveal_seed`). Requires unlock; NOT sensitive — it is not
        // passphrase-gated (the candidate is a brand-new identity the user is
        // creating, with no vault secret yet to re-authenticate against) and shows
        // no native dialog, exactly as the web reveals a freshly generated seed.
        CommandSpec {
            name: "reveal_candidate_seed",
            requires_unlock: true,
            sensitive: false,
        },
        // Let go of a seed that is not to become an identity.
        CommandSpec {
            name: "discard_candidate_identity",
            requires_unlock: false,
            sensitive: false,
        },
        // Whether the menu has an open file to save and to close.
        CommandSpec {
            name: "set_has_open_file",
            requires_unlock: false,
            sensitive: false,
        },
        // Copy a seed the window shows, marked as a secret.
        CommandSpec {
            name: "copy_seed",
            requires_unlock: true,
            sensitive: false,
        },
        // The seed of a candidate into a file, where the user says in the save dialog.
        CommandSpec {
            name: "export_candidate_seed_to_file",
            requires_unlock: true,
            sensitive: false,
        },
        // The ceremony's commit step: promote the previewed candidate into the
        // vault. This IS the identity creation, so it carries the same native
        // confirm the old inline generate did (sensitive + unlock-required).
        CommandSpec {
            name: "commit_candidate_identity",
            requires_unlock: true,
            sensitive: true,
        },
        CommandSpec {
            name: "import_identity",
            requires_unlock: true,
            sensitive: true,
        },
        CommandSpec {
            name: "archive_identity",
            requires_unlock: true,
            sensitive: true,
        },
        CommandSpec {
            name: "rename_identity",
            requires_unlock: true,
            sensitive: true,
        },
        CommandSpec {
            name: "export_seed_to_file",
            requires_unlock: true,
            sensitive: true,
        },
        // On-screen seed reveal: the single deliberate seed-to-webview path, gated
        // by a passphrase re-auth AND native confirmation, so it both requires
        // unlock and is sensitive.
        CommandSpec {
            name: "reveal_seed",
            requires_unlock: true,
            sensitive: true,
        },
        CommandSpec {
            name: "list_providers",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "add_provider",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "update_provider",
            requires_unlock: false,
            sensitive: false,
        },
        // Destroying a saved gateway connection and its keychain key is a
        // credential-management action gated by native confirmation. The gateway
        // key is a lower-sensitivity credential stored raw in the OS keychain,
        // orthogonal to the identity seeds, so this is NOT vault-gated: it proceeds
        // after the native confirm regardless of lock state (sensitive WITHOUT
        // requires_unlock — see `sensitive_commands_require_unlock`).
        CommandSpec {
            name: "delete_provider",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "set_active_provider",
            requires_unlock: false,
            sensitive: false,
        },
        // Writing a gateway credential is gated by native confirmation only. The
        // key is independent of identity (stored raw in the OS keychain), so the
        // write does not require an unlocked vault — native confirmation is the
        // guard (sensitive WITHOUT requires_unlock).
        CommandSpec {
            name: "set_provider_key",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "clear_provider_key",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "probe_provider",
            requires_unlock: false,
            sensitive: false,
        },
        // A balance read uses the keychain-gated key, so it requires unlock; it is
        // not sensitive (a read needs no confirmation dialog) and is excluded from
        // activity so a background poll does not hold the vault open.
        CommandSpec {
            name: "get_balance",
            requires_unlock: true,
            sensitive: false,
        },
        // The sync engine manages the PUBLIC global record mirror, which runs
        // while the vault is locked — so none of its commands require unlock, and
        // none is sensitive (no secret bytes returned, no native confirmation).
        CommandSpec {
            name: "sync_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "trigger_sync",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_sync_enabled",
            requires_unlock: false,
            sensitive: false,
        },
        // The inbox read-model is public local data (it records only that a
        // record is addressed to an identity, never plaintext), so listing it and
        // toggling its flags are safe while locked and never sensitive. The scan
        // that produces matches needs unlock, but it runs in the engine, not
        // through a command; `trigger_inbox_scan` only nudges that engine.
        CommandSpec {
            name: "list_inbox",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "inbox_status",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "trigger_inbox_scan",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_inbox_read",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "set_inbox_dismissed",
            requires_unlock: false,
            sensitive: false,
        },
        // Blocking a sender, listing blocked senders, and the unread count are all
        // public local read-model operations keyed by the sender's public signing
        // key — no secret material, safe while locked, never sensitive.
        CommandSpec {
            name: "set_sender_blocked",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "list_blocked_senders",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "inbox_unread_count",
            requires_unlock: false,
            sensitive: false,
        },
        // Opening an inbox item decrypts it with the addressed identity's keys, so it
        // requires an unlocked session. It is NOT sensitive: it returns no secret
        // bytes (content reaches the webview only through the `stream://` protocol)
        // and writes nothing.
        CommandSpec {
            name: "open_inbox_item",
            requires_unlock: true,
            sensitive: false,
        },
        // Opening a passphrase-sealed item needs NO vault material: the passphrase
        // IS the key, so it runs while locked.
        CommandSpec {
            name: "open_passphrase_item",
            requires_unlock: false,
            sensitive: false,
        },
        // Opening a PUBLIC (unsealed) item needs neither a key nor a secret: the
        // content was public on chain.
        CommandSpec {
            name: "open_public_item",
            requires_unlock: false,
            sensitive: false,
        },
        // Saving an open item writes its content to the disk, so it stands behind
        // native confirmation, with a path that comes solely from the native save
        // dialog. It needs no unlocked session of its own: a lock closes every open
        // item, so there is nothing left to save, and an item opened while locked
        // needed no key of the vault. Sensitive WITHOUT requires_unlock: see
        // `sensitive_commands_require_unlock`.
        CommandSpec {
            name: "save_opened_item",
            requires_unlock: false,
            sensitive: true,
        },
        // Closing an open item and cancelling a download only end something.
        CommandSpec {
            name: "close_opened_item",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "cancel_download",
            requires_unlock: false,
            sensitive: false,
        },
        // The standalone public verifier holds NO secret keys and answers with public
        // facts only, so it runs while locked and is never sensitive.
        CommandSpec {
            name: "verify_record",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "check_certificate",
            requires_unlock: false,
            sensitive: false,
        },
        // It opens the page of a transaction, whose address the core makes.
        CommandSpec {
            name: "open_in_explorer",
            requires_unlock: false,
            sensitive: false,
        },
        // Choosing and hashing files gives the window names, numbers and hashes, never
        // the content.
        CommandSpec {
            name: "pick_files",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "hash_file",
            requires_unlock: false,
            sensitive: false,
        },
        // A draft has what the user entered: names of files and public addresses.
        CommandSpec {
            name: "draft_list",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "draft_load",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "draft_save",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "draft_put_back",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "draft_delete",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "composition_keep",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "composition_kept",
            requires_unlock: false,
            sensitive: false,
        },
        // The archive of the user's data. What is secret goes into it only from an open
        // vault, which the command makes sure of; the rest of it can be saved and taken
        // over while the vault is locked. Opening one keeps what is secret in the core.
        CommandSpec {
            name: "save_archive",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "choose_archive",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "open_archive",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "compare_archive",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "import_archive",
            requires_unlock: false,
            sensitive: true,
        },
        CommandSpec {
            name: "close_archive",
            requires_unlock: false,
            sensitive: false,
        },
        // A price costs nothing and needs no secret.
        CommandSpec {
            name: "quote_request",
            requires_unlock: false,
            sensitive: false,
        },
        // Publishing spends, and signs with the identity. The user confirms it in the
        // window itself, as in a wallet, so there is no dialog of the system.
        CommandSpec {
            name: "publish_submit",
            requires_unlock: true,
            sensitive: false,
        },
        CommandSpec {
            name: "publication_continue",
            requires_unlock: true,
            sensitive: false,
        },
        // Seeing what is not finished, stopping it and giving it up spend nothing.
        CommandSpec {
            name: "publications_list",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "publication_outcome",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "publication_cancel",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "publication_place_files",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "publication_give_up",
            requires_unlock: false,
            sensitive: false,
        },
        // The Explorer reads the public records: browse/filter, one record, and
        // lookup by content hash or by file. No secret material crosses, nothing is
        // written, so every command is safe while locked and never sensitive.
        CommandSpec {
            name: "explorer_browse",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "explorer_record",
            requires_unlock: false,
            sensitive: false,
        },
        // Everything of one record: decode the stored canonical CBOR once and
        // project every facet (meta, locally-verified signatures, items + envelope
        // shape), with its versions. A pure local read + structural validation + signature
        // verification — no network, no secret keys, no decryption — so it is safe
        // while locked and never sensitive.
        CommandSpec {
            name: "record_detail",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "content_hash_search",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "records_of_file",
            requires_unlock: false,
            sensitive: false,
        },
        // The Sent ledger is local public metadata (lifecycle, recipient counts,
        // the content key). Listing it is safe while locked and never sensitive.
        CommandSpec {
            name: "list_sent",
            requires_unlock: false,
            sensitive: false,
        },
        // Chain-verify fetches the on-chain tx from a PUBLIC explorer and
        // byte-compares it to the locally-published bytes — no secret material, no
        // gateway, no write of any key — so it is safe while locked and not
        // sensitive (a read-and-compare, not a confirmable spend).
        CommandSpec {
            name: "verify_sent_chain",
            requires_unlock: false,
            sensitive: false,
        },
        // The address book is PUBLIC local data (signing keys + vouched receive
        // addresses, no secret material), so its CRUD is safe while locked and
        // never sensitive — no key write crosses, and a receive address is
        // validated structurally, not protocol-bound.
        CommandSpec {
            name: "list_contacts",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "add_contact",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "change_contact",
            requires_unlock: false,
            sensitive: false,
        },
        CommandSpec {
            name: "delete_contact",
            requires_unlock: false,
            sensitive: false,
        },
        // The labeled identity list reads vault-secret LABELS from the in-memory
        // bundle, so it requires unlock; it is not sensitive (a read returns no
        // seed/key and needs no native confirmation). As a read it carries no
        // unlock-freshness semantics; the UI fires it once on unlock.
        CommandSpec {
            name: "list_identities_labeled",
            requires_unlock: true,
            sensitive: false,
        },
        // The per-identity record counts are public local bookkeeping; safe while
        // locked, never sensitive.
        CommandSpec {
            name: "identity_record_counts",
            requires_unlock: false,
            sensitive: false,
        },
        // A certificate has nothing but public data, and is written where the user says.
        CommandSpec {
            name: "export_certificate",
            requires_unlock: false,
            sensitive: false,
        },
        // Exporting a mirrored record's canonical CBOR to a user-picked file. The
        // bytes are the record's PUBLIC on-chain metadata (what any explorer
        // serves), so the save needs no confirmation and no unlock — the OS dialog
        // is the sole path source. Safe while locked, never sensitive.
        CommandSpec {
            name: "export_record_cbor",
            requires_unlock: false,
            sensitive: false,
        },
        // Saving a composer Merkle batch's canonical leaves-list manifest to a
        // user-picked file (the private-manifest escape hatch). The bytes are
        // public-by-design (the user's own leaf digests + root, byte-identical to a
        // published manifest), so the save needs no confirmation and no unlock — the
        // OS dialog is the sole path source. Safe while locked, never sensitive.
        CommandSpec {
            name: "save_merkle_manifest",
            requires_unlock: false,
            sensitive: false,
        },
    ]
}

/// The commands that need none of the app's data: what the recovery screen calls, the
/// language the window opens in, and what replaces the app with a new version.
const WORKS_BEFORE_START: &[&str] = &[
    "startup_status",
    "startup_retry",
    "startup_use_copy",
    "startup_use_new_database",
    "startup_show_data_folder",
    "app_version",
    "get_locale",
    "update_status",
    "update_check",
    "update_download",
    "update_install",
    "set_update_channel",
    "set_updates_automatically",
    "open_releases_page",
];

/// Whether `command` may run while the app's data is not open. Enforced before
/// dispatch by [`enforce::guarded_invoke_handler`]: every other command here would
/// reach for a state that does not exist yet.
#[must_use]
pub fn works_before_start(command: &str) -> bool {
    WORKS_BEFORE_START.contains(&command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Extract the set of registered command names from the committed bindings.
    ///
    /// The generated bindings invoke each command as `__TAURI_INVOKE("name", …)`,
    /// where `name` is the exact registered snake_case command name. Parsing those
    /// literals gives the authoritative set of commands the webview can call,
    /// tied to the same artifact the `ipc_bindings_are_current` test pins. We
    /// scope extraction to the `commands` object to avoid matching anything in the
    /// events or runtime sections.
    fn registered_command_names(bindings: &str) -> BTreeSet<String> {
        let commands_block = bindings
            .split("export const commands")
            .nth(1)
            .and_then(|rest| rest.split("export const events").next())
            // If events are ever absent, fall back to the remainder of the file.
            .unwrap_or(bindings);

        let mut names = BTreeSet::new();
        let needle = "__TAURI_INVOKE(\"";
        for segment in commands_block.split(needle).skip(1) {
            // The invoked name is the literal immediately after the opening quote,
            // e.g. `__TAURI_INVOKE("app_version")`.
            if let Some(close) = segment.find('"') {
                names.insert(segment[..close].to_string());
            }
        }
        names
    }

    /// The catalogue must enumerate **exactly** the commands the app registers —
    /// no missing entries (a command shipping without lock/sensitive metadata)
    /// and no stale ones (a catalogue entry for a command that no longer exists).
    ///
    /// This binds the metadata table to the real command surface: adding a
    /// command to `collect_commands!` regenerates the bindings, and if its name is
    /// absent from the catalogue (or vice versa) this test fails.
    #[test]
    fn catalogue_matches_registered_commands() {
        let bindings = include_str!("../../../src/bindings.ts");
        let registered = registered_command_names(bindings);

        let catalogued: BTreeSet<String> = catalogue().iter().map(|s| s.name.to_string()).collect();

        assert_eq!(
            catalogued, registered,
            "the command catalogue and the registered commands disagree.\n\
             catalogued (declares lock/sensitive metadata): {catalogued:?}\n\
             registered (callable from the webview): {registered:?}\n\
             Every registered command must have a CommandSpec, and every \
             CommandSpec must correspond to a registered command."
        );
    }

    /// Command names must be unique — a duplicate would let two specs disagree on
    /// the gate flags for one command, and the lock gate's lookup would resolve to
    /// whichever came first.
    #[test]
    fn catalogue_names_are_unique() {
        let mut seen = BTreeSet::new();
        for spec in catalogue() {
            assert!(
                seen.insert(spec.name),
                "duplicate command in catalogue: {}",
                spec.name
            );
        }
    }

    /// Every sensitive command that acts on identity/session material must also
    /// require unlock — letting a locked app touch seed/identity material behind
    /// only a confirmation dialog would be wrong. Four kinds of command are the
    /// deliberate exception, guarded by native confirmation alone:
    ///
    /// - the gateway-credential ops — the gateway key is a lower-sensitivity
    ///   credential stored raw in the OS keychain, orthogonal to the identity
    ///   seeds;
    /// - `save_opened_item`: it acts on an item that is open already, and a lock
    ///   closes every item. What can be saved while locked was opened while locked,
    ///   which takes no key of the vault;
    /// - the ways out when the vault does not open: they are done without it;
    /// - `save_archive` and `import_archive`: most of an archive is no secret, and is there
    ///   while the vault is locked. For the identities and the API keys they look at the
    ///   vault themselves.
    ///
    /// This test pins both halves of the contract: the exception set is exactly
    /// these ops, and every OTHER sensitive command still requires unlock.
    #[test]
    fn sensitive_commands_require_unlock() {
        // The sensitive commands that are intentionally NOT vault-gated: the
        // gateway-credential ops (their target is independent of identity), the save
        // of an open item (a lock leaves none open), what one does about a vault that
        // does not open, and the archive, most of which is no secret.
        const NATIVE_CONFIRM_ONLY: &[&str] = &[
            "set_provider_key",
            "clear_provider_key",
            "delete_provider",
            "save_opened_item",
            "accept_refused_vault",
            "set_vault_aside",
            "save_archive",
            "import_archive",
        ];

        for spec in catalogue() {
            if !spec.sensitive {
                continue;
            }
            if NATIVE_CONFIRM_ONLY.contains(&spec.name) {
                assert!(
                    !spec.requires_unlock,
                    "confirm-only op {} must NOT require unlock (native confirm is its sole gate)",
                    spec.name
                );
            } else {
                assert!(
                    spec.requires_unlock,
                    "sensitive command {} acts on identity/session material and must require unlock",
                    spec.name
                );
            }
        }
    }
}
