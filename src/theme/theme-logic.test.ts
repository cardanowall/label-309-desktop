// Theme-resolution behaviour lock. Pins the pure mapping from a stored
// preference to the <html> class decision (and to the effective appearance under
// a given OS setting), plus the class-list mutation. No jsdom required: a tiny
// Set-backed stand-in implements the slice of DOMTokenList that
// `applyThemeClasses` uses.

import { describe, expect, it } from 'vitest';

import { applyThemeClasses, htmlClassForTheme, resolveAppearance } from './theme-logic';

// Minimal DOMTokenList stand-in (add/remove over a Set) so the class-mutation
// logic is testable without a DOM.
function fakeClassList(initial: string[] = []): DOMTokenList & { has: (c: string) => boolean } {
  const set = new Set(initial);
  return {
    add: (...c: string[]) => c.forEach((x) => set.add(x)),
    remove: (...c: string[]) => c.forEach((x) => set.delete(x)),
    contains: (c: string) => set.has(c),
    has: (c: string) => set.has(c),
  } as unknown as DOMTokenList & { has: (c: string) => boolean };
}

describe('htmlClassForTheme', () => {
  it("maps 'dark' to the dark class", () => {
    expect(htmlClassForTheme('dark')).toBe('dark');
  });
  it("maps 'light' to the light class", () => {
    expect(htmlClassForTheme('light')).toBe('light');
  });
  it("maps 'system' to no explicit class (CSS resolves it)", () => {
    expect(htmlClassForTheme('system')).toBeNull();
  });
});

describe('resolveAppearance', () => {
  it('returns the forced palette for explicit preferences regardless of OS', () => {
    expect(resolveAppearance('dark', false)).toBe('dark');
    expect(resolveAppearance('light', true)).toBe('light');
  });
  it("follows the OS setting for 'system'", () => {
    expect(resolveAppearance('system', true)).toBe('dark');
    expect(resolveAppearance('system', false)).toBe('light');
  });
});

describe('applyThemeClasses', () => {
  it("adds 'dark' and removes 'light' for the dark preference", () => {
    const cl = fakeClassList(['light']);
    applyThemeClasses(cl, 'dark');
    expect(cl.has('dark')).toBe(true);
    expect(cl.has('light')).toBe(false);
  });

  it("adds 'light' and removes 'dark' for the light preference", () => {
    const cl = fakeClassList(['dark']);
    applyThemeClasses(cl, 'light');
    expect(cl.has('light')).toBe(true);
    expect(cl.has('dark')).toBe(false);
  });

  it("removes BOTH classes for 'system'", () => {
    const cl = fakeClassList(['dark']);
    applyThemeClasses(cl, 'system');
    expect(cl.has('dark')).toBe(false);
    expect(cl.has('light')).toBe(false);
  });

  it('is idempotent: re-applying the same preference keeps exactly one class', () => {
    const cl = fakeClassList();
    applyThemeClasses(cl, 'dark');
    applyThemeClasses(cl, 'dark');
    expect(cl.has('dark')).toBe(true);
    expect(cl.has('light')).toBe(false);
  });
});
