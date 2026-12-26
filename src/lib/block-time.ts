// Shared formatting of a record's on-chain block time — the proof's anchor.
//
// A record's block time (unix seconds, decimal string, nullable until anchored)
// is the load-bearing timestamp across the product: it is the moment the proof
// is provably no-later-than. Both the Explorer and the Inbox render it, so the
// formatters live here in one place rather than being re-derived per surface.

// A concise absolute date-time, e.g. "15 Jun 2026, 14:30". The formatter must be
// built for the ACTIVE app locale, not the platform default — the app can be in a
// different language than the OS — so the options live here and the locale is a
// per-call argument. Constructing an `Intl.DateTimeFormat` is not free, so one
// formatter is memoised per resolved locale.
const ABSOLUTE_FORMAT_OPTIONS: Intl.DateTimeFormatOptions = {
  day: 'numeric',
  month: 'short',
  year: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
};

const formatterCache = new Map<string, Intl.DateTimeFormat>();

function absoluteFormatFor(locale: string): Intl.DateTimeFormat {
  let formatter = formatterCache.get(locale);
  if (formatter === undefined) {
    formatter = new Intl.DateTimeFormat(locale, ABSOLUTE_FORMAT_OPTIONS);
    formatterCache.set(locale, formatter);
  }
  return formatter;
}

// The largest block time (unix seconds) any formatter here can safely turn into a
// `Date`. A JS `Date` only represents an instant within abs(ms) ≤ 8.64e15, and
// every caller multiplies seconds by 1000, so the representable second range is
// abs(seconds) ≤ 8.64e12. A finite-but-out-of-range value (a malformed or
// adversarial DTO) survives `Number.isFinite`, then throws a RangeError the first
// time `Intl.DateTimeFormat(...).format(new Date(seconds * 1000))` (or
// `toISOString`, or a relative-time formatter) touches the invalid `Date` —
// blanking the whole surface. Clamping at the shared parse means every caller
// reads such a value as absent and renders its existing "not anchored" path.
const MAX_BLOCK_TIME_SECONDS = 8.64e12;

// Parse a unix-seconds decimal string to a finite, positive, representable number
// of seconds, or null when absent / unparseable / non-positive / out of the range
// a `Date` can hold. Exported so a surface that needs the raw instant (e.g. to
// feed a relative-time formatter) shares this one parse — and the same clamp —
// rather than re-deriving the anchored check.
export function blockTimeSeconds(secs: string | null): number | null {
  if (secs === null) {
    return null;
  }
  const value = Number(secs);
  return Number.isFinite(value) && value > 0 && value <= MAX_BLOCK_TIME_SECONDS ? value : null;
}

// Format a block time as a concise absolute date-time in the active locale, or a
// dash when the record is not yet anchored (no block time). Every caller passes
// the active `useLocale()`, so the app never falls back to the OS-default locale.
export function formatBlockTime(secs: string | null, locale: string): string {
  const value = blockTimeSeconds(secs);
  return value === null ? '—' : formatFileTime(value, locale);
}

// The same for the time of a file, in unix seconds. Unlike a block, a file may be from
// 1970 or before: disks that keep no times say so.
export function formatFileTime(secs: number, locale: string): string {
  return absoluteFormatFor(locale).format(new Date(secs * 1000));
}
