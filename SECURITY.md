# Security

CardanoWall Desktop keeps the keys of its users and opens files that strangers sent. Please tell
us about a weakness before you tell anybody else.

## Reporting

Use _Security → Report a vulnerability_ of this repository, or write to `hello@cardanowall.com`.
Say what can be done, how, and in which version (_Settings → About_). Do not send a seed, a
passphrase or a private file, also not one you made for a test and use elsewhere.

You get an answer within three working days. We agree with you on when to make it public, and name
you if you like.

Only the newest version of each channel gets fixes. The app finds new versions by itself, and
installs one when you say so.

## What the app promises

- **Seeds and private keys do not leave the core** (`src-tauri`), and no gateway or other server
  is ever sent one. The one exception is a user who saves or reveals a seed. If it is that of an
  identity in the vault, the system asks before. A new one is shown while it is made, to be saved.
- **What is shown is not trusted.** The window has no way to a private key. A document that was
  opened runs no script and asks for nothing from the network, so its sender does not learn that it
  was read.
- **A verdict on a record comes from this computer.** A gateway can keep a record back, but cannot
  make the app call a false one genuine.
- **A new version is installed only if the key of its channel signed it as that version for that
  system.** See [RELEASING.md](RELEASING.md).
- **The app reports nothing about its user.** It has no telemetry. By itself it talks to the
  gateway you chose, and when it starts and once a day after that it reads a public file on GitHub
  to learn of new versions, which can be turned off in _Settings → About_.

A way around any of these is what we want to hear of most.

## What it does not promise

- Protection from a program that runs with your rights on your computer. It can read what you type
  and what is on the screen.
- That a locked app has no secret in memory. The seeds and private keys of the vault are wiped when
  it is locked. But work that is under way at that moment has its copy until it ends, and a
  publication keeps the API key of its gateway until it is done. The app does not wipe what was on
  the screen or on the clipboard. And on macOS it reads the keychain once and keeps what was in it
  until you quit: the key of a vault that opens without a passphrase, and the API keys of your
  gateways. Otherwise the system would ask for your password again and again.
- That nobody keeps a seed you copied. The app marks it as a secret, which is not to go into a
  history or to your other devices. Whether a manager of clipboards heeds that is up to its makers.
  And on Linux, what you select in the field for a seed is on a clipboard without that mark.
- That an older copy of the vault is told at once. This computer remembers the last state it has
  seen, in the keychain. If the keychain does not let the app in, a vault that needs only a
  passphrase opens all the same. The app compares once it is let in, with the last state that it
  could note there.
- That a deleted file cannot be recovered from the disk.
- That nobody learns which records you look at. The gateway sees what is asked of it.

A weakness of the standard itself belongs to
[`label-309`](https://github.com/cardanowall/label-309/security), and one of the cryptography or of
the verification to [`label-309-rs`](https://github.com/cardanowall/label-309-rs/security). If you
are not sure, write to us here.
