// Where the app runs, as far as the window has to know: on macOS the buttons that close
// and resize the window lie over its content, and shortcuts are written with symbols.

export const IS_MAC = navigator.userAgent.includes('Macintosh');

// A shortcut the way the system writes it. `key` is the key beside ⌘ or Ctrl.
export function shortcutLabel(key: string): string {
  return IS_MAC ? `⌘${key}` : `Ctrl+${key}`;
}
