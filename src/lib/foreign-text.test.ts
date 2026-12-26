import { describe, expect, it } from 'vitest';

import { withUnseenShown } from './foreign-text';

describe('withUnseenShown', () => {
  it('shows what turns a text around, hides in it or breaks its line', () => {
    expect(withUnseenShown('invoice\u202Efdp.exe')).toBe('invoice[U+202E]fdp.exe');
    expect(withUnseenShown('a\u200Bb\u2066c\nd\u2028e\u{E0041}')).toBe(
      'a[U+200B]b[U+2066]c[U+000A]d[U+2028]e[U+E0041]',
    );
  });

  it('leaves names of any language as they are', () => {
    for (const name of ['Отчёт 2026.pdf', '報告書.pdf', 'می‌خواهم.txt', '👩‍💻.png', 'a b']) {
      expect(withUnseenShown(name)).toBe(name);
    }
  });
});
