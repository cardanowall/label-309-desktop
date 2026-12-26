import { type ReactElement } from 'react';

import { IS_MAC } from '../lib/platform';

// Where the window has no title bar of its own, its buttons lie over the top of the
// content, and this is the room for them and the place to move the window by. For the
// sidebar, and for the screens that are shown in place of the whole app.
export function WindowStrip(): ReactElement | null {
  return IS_MAC ? <div data-tauri-drag-region className="h-13 shrink-0" /> : null;
}
