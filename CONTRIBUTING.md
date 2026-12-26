# Contributing

Thank you for looking into this. For anything larger than a small fix, open an issue first, so that
nobody works for nothing. By taking part you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).
Report a weakness as [SECURITY.md](SECURITY.md) says, not in an issue.

## What belongs here

The app: its window (`src`), its core (`src-tauri`) and its packages. How records are built, sealed
and verified is in the Rust SDK, [`label-309-rs`](https://github.com/cardanowall/label-309-rs), and
what a record is in the standard, [`label-309`](https://github.com/cardanowall/label-309).

## Before you open a pull request

The [README](README.md) says how to build and test. CI runs the same on macOS, Windows and Linux.
Beyond that:

- **A fix comes with a test** that fails without it. Test what the app does, not how it is worded or
  styled.
- **Secrets stay in the core.** No command gives the window a key, no error message contains one, and
  whatever is sensitive asks the user through a dialog of the system.
- **A new command** needs an entry in `catalogue()` in `src-tauri/src/ipc/mod.rs`, which says what
  has to be open before it answers. `src/bindings.ts` is generated: run
  `REGENERATE_BINDINGS=1 cargo test --lib -- bindings` in `src-tauri`.
- **A new text** is there in all ten languages at once (`src/messages`, and `src-tauri/i18n` for
  what the system shows), written as somebody would say it in that language.
- **A new or newer library, font or picture** comes with its licence: run
  `node scripts/licenses.ts`, which writes them all to `src/licenses.json`, for the app to show. It
  says which one has no text or a licence that is not allowed. Whether to allow another one is for
  the maintainers to say.
- **A change of the database** is a new file in `src-tauri/migrations`. One that was given out is
  never edited.

## Sign your work

Every commit needs a line `Signed-off-by: Your Name <you@example.com>` (`git commit -s`). With it
you state the [Developer Certificate of Origin](https://developercertificate.org): that you have the
right to give this work to the project under its license, [Apache-2.0](LICENSE).
