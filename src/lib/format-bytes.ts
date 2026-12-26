// How big something is, in words of the language of the app: "1.5 MB", "1,5 МБ", "1,5 Mo".

const UNITS = ['byte', 'kilobyte', 'megabyte', 'gigabyte'] as const;
const STEP = 1000n;

// The core gives sizes as decimal strings, for a number of JavaScript is not exact beyond
// 2^53. The unit is chosen on the exact number, and only what is shown is rounded. What is
// no size counts for none: a readout must not break the screen it is on.
export function formatBytes(bytes: string, locale: string): string {
  const exact = /^\d+$/.test(bytes) ? BigInt(bytes) : 0n;
  let unit = 0;
  let scale = 1n;
  while (unit < UNITS.length - 1 && exact >= scale * STEP) {
    scale *= STEP;
    unit += 1;
  }
  return new Intl.NumberFormat(locale, {
    style: 'unit',
    unit: UNITS[unit],
    // There is no short name of a byte that agrees with its number.
    unitDisplay: unit === 0 ? 'long' : 'short',
    maximumFractionDigits: 1,
  }).format(Number(exact) / Number(scale));
}
