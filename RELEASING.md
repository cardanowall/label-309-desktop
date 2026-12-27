# Releasing the app

A version is given out by pushing a tag. Everything else happens in
[`release.yml`](.github/workflows/release.yml): the tests on three systems, the builds, the
signatures of the updates, the release, and at the end the word to the installed apps.

- [How an installed app learns of a version](#how-an-installed-app-learns-of-a-version)
- [What has to be there once](#what-has-to-be-there-once)
- [Giving out a version](#giving-out-a-version)
- [When something goes wrong](#when-something-goes-wrong)
- [Changing a key](#changing-a-key)

## How an installed app learns of a version

There are two channels. `1.2.0` goes to **stable**, `1.3.0-beta.1` goes to **beta**, and no
other form of a version is taken. Who chose beta in the settings is offered whichever of the two
is newer, so nobody is left on a trial once the finished version is out.

A channel is a file with the newest version, the addresses of its packages and their signatures.
The files are in the branch `channels`, where every change of them is a commit, and GitHub Pages
gives them out from there. The app knows their addresses and the public key of each channel from
[`tauri.conf.json`](src-tauri/tauri.conf.json).

The file itself is not signed, and the app believes nothing in it. It installs a package only if
the key of the channel signed exactly these bytes as exactly this version for exactly this kind
of system. So whoever takes over the hosting can hide a new version from users, but can give
them neither a package of their own nor an old version as a new one.

Two things say where a package comes from, and nothing else does:

|                       | Who checks it                            | What it says                                         |
| --------------------- | ---------------------------------------- | ---------------------------------------------------- |
| Key of a channel      | The app that is installed                | This version may take the place of the one here      |
| Attestation by GitHub | Who installs a file by hand, with a tool | `release.yml` built this file from the code of a tag |

There is no certificate of Apple or Microsoft behind the app. So macOS and Windows warn before
the first start of a package that was installed by hand. The
[README](README.md#the-first-start) says what to do then, and the release repeats it. What the app
installs by itself starts without a warning.

The macOS app has a signature all the same, made without a certificate (`signingIdentity` in
`tauri.conf.json`). It says nothing of who made the app, but a Mac with Apple silicon starts
nothing without one. It is another one in each version. The keychain goes by it, and so macOS asks
the user after an update whether the new version may read what the one before it has kept there. It
is all in one item, so it asks once.

## What has to be there once

**Lose the key of a channel, and nobody who has the app gets another version by itself. Let
somebody else have it, and they can give all of them a version of their own.** Everything below
follows from that.

### 1. The settings of the repository

An administrator sets them with the [GitHub CLI](https://cli.github.com), once the first commit is
there:

```sh
bash scripts/repository-settings.sh <the GitHub name of who allows a release>
```

- **Three environments.** `update-signing-stable` and `update-signing-beta` have the key of a
  channel, `github-pages` gives the channels out. This person has to let a job in each time, and no
  administrator can go around that. Only a tag `v*` gets there, and to `github-pages` also the
  branch `main`.
- **Rules.** Only this person makes a tag `v*`, and nobody moves or deletes one. Nobody deletes the
  branch `channels` or pushes to it by force.
- **Immutable releases.** The files of a version stay as they were given out, and no others come
  under its tag. The text of a release can still change, and whoever may write to the repository can
  delete it.
- **Pages** come from GitHub Actions, and a weakness can be reported in private.

Whoever may change these settings can also undo them. And whoever may write to the repository can
change a file in the branch `channels` or make a release by hand. No installed app takes a package
from there, but people may. So let nobody write to it who does not give out versions, and see that
each of them has a second factor.

### 2. The keys of the channels

Make them after the settings, which make the environments for them, and before the first version.
Use a computer you trust, a terminal of your own, and the GitHub CLI signed in as an
administrator:

```sh
pnpm install --frozen-lockfile
node scripts/update-keys.ts
```

It asks for a password for each of the two keys and puts everything in its place: the private keys
into the folder `~/label-309-keys`, those and the passwords into the environments as `UPDATE_KEY`
and `UPDATE_KEY_PASSWORD`, and the public keys into `src-tauri/tauri.conf.json`. Before anything
goes to GitHub it has shown that each private key is that of its public key. A mistake there would
only be noticed when the first users have an app that no version can replace. Commit
`tauri.conf.json`: a build without the keys asks nobody for new versions, and `release.yml` refuses
to make a release of it.

Keep the private keys and the passwords in two places that do not depend on each other and that
at least two people can get to, for example a password manager and paper in a safe. GitHub gives
no secret back, so what is stored there is not a copy.

## Giving out a version

1. Set the version in `src-tauri/Cargo.toml`, and let `cargo check` in `src-tauri` write it to
   `Cargo.lock`. Nothing else has one.
2. Give it a section `## [1.2.0]` in `CHANGELOG.md`. It becomes the text of the release, together
   with what the README says of the first start and of where a file was made. See all of it with
   `node scripts/release.ts notes v1.2.0`.
3. Try the way of an update on your own computer: `node scripts/try-update.ts`. It builds two
   versions, installs the older one and has it replaced by the newer.
4. Ask whether all of it is ready: `node scripts/release.ts check v1.2.0`. The workflow asks
   the same first.
5. Start the workflow [`release`](.github/workflows/release.yml) by hand on `main`, with the tag
   that the version is going to have. It tests and builds everything as for a release, and stops
   before the signing. A tag is never moved, so whatever fails after it costs the version its number.
6. Push the tag: `v1.2.0`.
7. Once everything is built, GitHub asks you to allow the signing. Before you do, install the
   packages by hand on each system: they are among the artifacts of the run by then. What comes
   next is the release, whose files stay as they are.
8. At the end GitHub asks you to allow the word to the apps. Until then no app is offered the
   version.

The first version of all needs nothing more. The channel that has no version yet gets a file that
says so.

Whoever opens a database of a newer version with an older app is shown a screen that offers the
newer one. So a version that changes the database can be given out like any other, but is not to
be taken back lightly.

## When something goes wrong

**A version is bad.** Start the workflow [`channel`](.github/workflows/channel.yml) by hand with the
tag of the version before, or with `stable` or `beta` if there is none: then the channel names no
version. After that, do not repeat the last job of the bad one, which would name it again. Around [a
change of the key](#changing-a-key) there is more to it. An app that has not installed the bad one
drops it when it asks the next time, also if it has it already. Who has installed it keeps it: no
app installs an older version, whatever a channel says. Give out a new version with the fix. Mark
the bad one as such in its release, but leave its files, which some app may be fetching.

**The release stopped half way.** Until its last job, no app knows of it. Repeat only the jobs that
failed, which can be done for 30 days: the others would make other files. If the code has to
change, delete the draft and give the next number a tag. A tag is never moved.

**An app says that the package is not genuine.** Compare the file of the release with
`SHA256SUMS`, and [ask GitHub](README.md#where-a-file-was-made) where it was made. If both are as
they should be, something on the way to that user changes files. If one is not, go on as if the
repository were taken over.

**The repository or a workflow was taken over, but not the key of a channel.** Whoever did it
cannot make installed apps take anything. They can put a bad package on the page for those who
come for the first time. If they could change `release.yml` or make a tag, GitHub attests that
package too.

1. End the sessions and tokens of everybody with access, and take the secrets out of the
   environments.
2. Take down what was put there and say so in the release and in a security advisory, with the
   checksums. The commits of the branch `channels` tell what the apps were sent for, and since when.
3. Look at the settings and the workflows for what was left behind, and set both anew.
4. Give out a new version, and ask everybody who installed the bad one by hand to replace it. Their
   seeds and API keys have to be taken as known.

**The key of a channel is known to somebody else.** They also need the hosting or a place
between it and the users to do anything with it. Give out a version with a new key at once, as
below, and say why. Until a user has it, the app of that user would take a package signed with
the old key.

**The key of stable is lost.** The installed apps cannot be told anything. Change the key, give
out the version, and ask everybody to install it by hand.

**The key of beta is lost.** Whoever is on beta takes the versions of stable too. So give out a
stable version that has a new key and the next file for beta. It needs no `before`, since the old
key signs nothing any more.

## Changing a key

An app knows one key for each channel, so the way to a new one leads over a version that the old
key signed and that has the new key in it.

1. Make a new pair, with a password of its own. Leave the old key and its password in the
   environment for now.

   ```sh
   pnpm tauri signer generate --write-keys ~/label-309-keys/stable-2.key
   ```

2. In `src-tauri/tauri.conf.json`, give the channel the new public key and the next number in
   the name of its file, and put what was there under `before`:

   ```json
   "stable": {
     "endpoint": "https://cardanowall.github.io/label-309-desktop/stable-2.json",
     "pubkey": "the new one",
     "before": {
       "endpoint": "https://cardanowall.github.io/label-309-desktop/stable-1.json",
       "pubkey": "the old one"
     }
   }
   ```

3. Show that the private key is that of the public key you put there:

   ```sh
   read -rs password
   UPDATE_KEY="$(cat ~/label-309-keys/stable-2.key)" UPDATE_KEY_PASSWORD="$password" \
     node scripts/release.ts prove stable
   unset password
   ```

4. Give out a version as always. Because of `before` it is checked against the old key and named
   in the old file, where the installed apps look.
   Should it be a bad one, start the workflow `channel` on its tag, where `before` is in the
   configuration, with the version before it.
5. Take `before` out again, and put the new private key and its password into the environment, as
   `UPDATE_KEY` and `UPDATE_KEY_PASSWORD`. Every later version goes to `stable-2.json`. The first
   of them has none before it there: should it be a bad one, start `channel` with `stable`.
6. Leave `stable-1.json` as it is for good. An app that has not been started for years still finds
   the version with the new key there, and gets everything after that from the new file.

The other channel is not affected. Somebody on beta checks what comes from each channel with the
key of that channel.
