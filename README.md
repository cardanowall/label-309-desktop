# CardanoWall Desktop

A vendor-neutral desktop client for the **Label 309** Proof-of-Existence
standard: a secure mail client for proofs of existence.

You add one or more identities (each a 32-byte seed you paste or generate),
point the app at any Label 309 gateway you choose, and from then on it behaves
like a desktop mail client: an inbox of sealed proofs addressed to you, a sent
folder of everything you published, a compose window to notarize or seal new
content, a local explorer over the public on-chain record index, and an address
book of correspondents.

It is **offline-first**: everything already synced is fully usable with no
network. **Private keys never leave the device and are never sent to any
gateway**: all cryptography (unlock, trial-decrypt, signing, verification) runs
locally in the Rust core, built on the public `cardanowall` Rust SDK.

## Installing it

Every version is on the [releases page](https://github.com/cardanowall/label-309-desktop/releases):

| System                                    | Package                                                               |
| ----------------------------------------- | --------------------------------------------------------------------- |
| macOS 14.4 or newer, Apple or Intel       | `…-macos.dmg`                                                         |
| Windows 10 or 11                          | `…-windows-x64-setup.exe`, for one user, without administrator rights |
| Linux with glibc 2.35 or newer, x64/arm64 | `.AppImage`, which brings its webview along, or `.deb` or `.rpm`      |

An `.AppImage` starts once it may be run: `chmod +x`, or the file's properties. On a system without
FUSE it needs `--appimage-extract-and-run` as well, or take the `.deb` or the `.rpm`.

On Linux the vault can be opened by the keychain of the system if there is a Secret Service, such
as GNOME Keyring or KWallet. Without one it is opened by a passphrase.

The app replaces itself by newer versions when you say so. Where they come from and how they are
checked is in [RELEASING.md](RELEASING.md).

### The first start

The app has no certificate of Apple or Microsoft, so macOS and Windows say that they do not know
who made it. First see where the file was made, as it says below. Then allow this one app, and leave
the protection of the system on.

- **macOS**: drag the app from the disk image to _Applications_ and open it there. macOS says that
  it cannot check the app for malware. Choose _Done_, not _Move to Trash_. Within an hour, open
  _System Settings → Privacy & Security_, go down to _Security_, choose _Open Anyway_, confirm it, and
  enter the password of your Mac. From then on the app opens like any other.
- **Windows**: the browser may ask whether to keep the file. When you run it, Windows says that it
  _protected your PC_. Choose _More info_, then _Run anyway_. If _Smart App Control_ is on, Windows
  11 may block the app altogether, and lets nobody make an exception for one app. Then it cannot be
  used there.
- **Linux** does not ask.

The warning comes back only for a version that you download yourself. Those that the app installs
start without it. But on macOS, a new version has to be let into the keychain again: the system
asks for the password of your Mac to let the app use _CardanoWall Desktop_. That is what the version
before kept there: the key of a vault that opens without a passphrase, and the API keys of your
gateways. Choose _Always Allow_, which is good until the next version. If you choose _Deny_, nothing
is lost: a vault with a passphrase still opens, and the app asks again when you want it to.

### Where a file was made

GitHub keeps a record of what its machines built from which code. With the
[GitHub CLI](https://cli.github.com), signed in to any account:

```sh
gh attestation verify <file> --repo cardanowall/label-309-desktop --signer-workflow cardanowall/label-309-desktop/.github/workflows/release.yml --source-ref refs/tags/v<version>
```

Install the file only if this succeeds. `SHA256SUMS` next to it only tells whether the download is
whole: whoever could change a file there could change the sums too.

## What it does

- **Identities**: any number of them, each from its own seed, in an encrypted vault on this
  computer. Create, import, save, archive.
- **Inbox**: finds the sealed records that are for you by trying your keys on this computer, and
  opens and shows the files in them.
- **Compose**: publishes files, hashes or lists of hashes, for everybody or sealed to people or to
  a passphrase, and goes on where an interrupted publication stopped.
- **Sent**: what you published and how far it is, checked against the chain and not only by the
  word of the gateway.
- **Explorer**: the public records of the chain, kept here and searchable by transaction, hash or
  file.
- **Verify**: any record against the chain and its content, without a gateway.
- **Contacts**, **drafts**, and a **backup** in one file of what is only on this computer. You say
  whether the seeds of your identities and the API keys go into it, and _Restore from a backup_
  brings it back, here or on another computer.
- Any number of gateways, ten languages, the keyboard and screen readers throughout.

## What it talks to

- **The gateway you chose**: the public records, your balance, and what you publish. It never gets
  a seed, a private key, or word of which records you could open.
- **Public servers of Cardano and Arweave**, when you verify a record or open its content.
- **GitHub**, when the app starts and once a day after that, for a public file that names the
  newest version, and for the package of that version when you want it. It learns your IP address,
  as any website does, and from the package which system you have. _Settings → About_ turns it off.

There is no telemetry and no reporting of crashes.

## Architecture

A single binary, split along a hard security boundary:

- **Rust core** (`src-tauri/`) owns everything sensitive: the cryptographic
  engine, the encrypted identity vault, local storage, the sync engine, and all
  network egress. It exposes a small, typed, auditable command surface to the
  UI. No command returns a private key, and a seed only leaves the core when the
  user asks to see it in order to back it up.
- **Webview** (`src/`) is a renderer only (React + Vite + Tailwind). It asks the
  core to perform operations through generated, type-safe bindings; it holds no
  secrets and cannot reach core memory.

The TypeScript bindings in `src/bindings.ts` are **generated** from the Rust
command definitions and committed; the test suite regenerates them and CI fails
on any drift, so the two sides can never diverge.

## Build

Requires a recent stable Rust toolchain and Node.js with `pnpm`, plus the
[Tauri v2 system prerequisites](https://tauri.app/start/prerequisites/) for your
platform.

A build of your own is offered the versions that are given out here, like any other, and one that
you let it install takes its place. Turn that off in _Settings → About_, or leave the `pubkey` of the
channels in `src-tauri/tauri.conf.json` empty: such a build asks nobody.

```sh
pnpm install

# Run the app in development (frontend + Rust core, hot-reloaded).
pnpm dev

# Type-check the frontend.
pnpm typecheck

# Build a release bundle for the host platform.
pnpm build
```

The Rust core lives in `src-tauri/`; run the Rust gates from there:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

One more suite starts the app itself, with its real pages, and goes the way of two users
through it: publish, receive, open, check, replace. Its gateway, chain and storage are its
own, so it needs no account and no network. The windows stay hidden unless `CW_E2E_SHOW` is
set. The pages have to be built first:

```sh
pnpm build:frontend
cd src-tauri && cargo test --features e2e --test journey
```

And one more builds two versions of the app, installs the older one in a folder of its own, and
has it replaced by the newer one, after it has refused a package that was changed on the way:

```sh
node scripts/try-update.ts
```

`app-icon.png` is the source artwork for the platform icon set. Regenerate the
set after changing it:

```sh
pnpm tauri icon app-icon.png
```

That writes `src-tauri/icons/` (the PNG sizes, `icon.icns`, `icon.ico`, and the
Windows Store logos). The command also emits iOS and Android icon directories,
which this desktop-only app does not ship: delete them if they reappear.

## License

Apache-2.0. See [LICENSE](./LICENSE).

The app also has the work of others in it: libraries, fonts and data. Their licences are in
`src/licenses.json`, and in the app in _Settings → About_.

## Links

- [How a version is given out](RELEASING.md) and [what changed in each](CHANGELOG.md)
- [How to contribute](CONTRIBUTING.md) and [how to report a weakness](SECURITY.md)
- The standard: <https://label309.org>
- Source and the wider ecosystem: <https://github.com/cardanowall>
