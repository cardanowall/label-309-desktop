// The clipboard of the system, for tests: jsdom has none.

import { vi } from 'vitest';

// Give the page an empty clipboard. Returns what was put there, the last thing at the end.
export function playClipboard(): string[] {
  const copied: string[] = [];
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: {
      writeText: vi.fn(async (text: string) => {
        copied.push(text);
      }),
    },
  });
  return copied;
}

// Have the system let nothing be copied from now on.
export function refuseCopies(): void {
  vi.mocked(navigator.clipboard.writeText).mockRejectedValue(new DOMException('no'));
}
