// What the core answers when a file opens: a picture, unless a test says otherwise.

import type { OpenedItemDto_Serialize } from '../bindings';

export function openedItem(
  overrides: Partial<OpenedItemDto_Serialize> = {},
): OpenedItemDto_Serialize {
  return {
    token: 'token-1',
    render: 'raster',
    label: 'image',
    ext: '.png',
    mime: 'image/png',
    size_bytes: '2048',
    is_denylisted: false,
    ...overrides,
  };
}
