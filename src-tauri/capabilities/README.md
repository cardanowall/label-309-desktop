# What the window may do

The app has one window, `main`, and it shows the app's own pages. There are two ways
from it to the core:

- **Tauri's own commands** (`plugin:…`) are closed unless a file in this folder opens
  them. `main.json` opens four: the window may start and stop listening to events, and be
  moved and zoomed by its top, since on macOS its own bars are in the place of the title
  bar. It has no access to files, the network, the shell, dialogs, notifications or other
  windows.
  The core shows dialogs and notifications, opens links in the browser, and remembers the
  size of the window without being asked by a page. What a page can do by itself, like in
  any browser, is not decided here: a button that copies writes to the clipboard.
- **The commands of the app** (`src/ipc`) are open to the window and pass one gate before
  they run (`src/ipc/enforce.rs`): the request has to come from a page of the app, the
  app's data has to be open, and for whatever needs the vault, the vault too. Only what
  the recovery screen needs is answered while the data is not open. What is sensitive is
  confirmed in a dialog of the system.

A page reaches both through one bridge (`src/ipc/bridge.js`), which has the key without
which Tauri answers nothing.

## Opened content

A document somebody sent is shown in a frame inside the same window, so permissions by
window do not tell it from the app. These do:

1. The frame runs no script and has no origin (`sandbox` without any allowance).
2. The core serves the document with a policy that forbids scripts, requests and frames
   (`src/stream`).
3. There is no bridge in a frame, so what is shown there does not have the key and can ask
   for nothing, neither of the app nor of Tauri.
4. A request that still came from there would carry the origin of the content, and the
   gate refuses every origin but the app's (`src/origin.rs`).

## Adding a window

Give it a file of its own here, with only what it needs. If it shows anything but the
app's own pages, or needs fewer commands than the main window, declare the commands of
the app in `build.rs` (`tauri_build::AppManifest::commands`), so that each of them is
closed until a file opens it.
