// Money formatting for the gateway's USD money unit.
//
// Every money value on the gateway data plane — a quote's `amount`, the account
// `balance_usd_micros` — is a decimal string of **micro-USD** (millionths of a
// dollar). The composer used to render `amount` verbatim, which printed a
// 5-cent quote as "49293 USD" and made affordability ("balance < cost") compare
// dollars against micro-USD, so it always read "insufficient". Both the price
// and the balance must pass through this one helper, and affordability must
// compare in micro-USD (see the composer), never after a float divide.
//
// Mirrors the CLI's `format_usd_micros`: round to the nearest cent, then render
// with the ACTIVE locale's currency conventions (grouping + decimal separators,
// symbol placement) via `Intl.NumberFormat`. The nearest-cent rounding stays on
// BigInt so it is exact for any realistic balance; only the already-rounded,
// two-decimal value crosses to `Number` for formatting.

const MICROS_PER_CENT = 10_000n;
const HALF_CENT = 5_000n;

// A breakdown row renders to four decimals, so its rounding unit is a
// ten-thousandth of a dollar (1/10000 USD = 100 micro-USD), half that being the
// round-to-nearest tie point.
const MICROS_PER_TEN_THOUSANDTH = 100n;
const HALF_TEN_THOUSANDTH = 50n;

// Render a micro-USD decimal string as a localized USD amount (`$X.XX` in en,
// `X,XX $` in de, and so on). A malformed input is returned unchanged rather than
// throwing — a display helper must never crash the surface. Every caller passes
// the active `useLocale()`, so grouping/decimal separators follow the app locale
// rather than the OS default.
export function formatUsdMicros(micros: string, locale: string): string {
  let value: bigint;
  try {
    value = BigInt(micros);
  } catch {
    return micros;
  }
  const negative = value < 0n;
  const abs = negative ? -value : value;
  // Nearest-cent rounding (half up) on BigInt keeps the whole computation exact;
  // the result is an integer count of cents.
  const totalCents = (abs + HALF_CENT) / MICROS_PER_CENT;
  const dollars = Number(totalCents) / 100;
  const signed = negative ? -dollars : dollars;
  return new Intl.NumberFormat(locale, {
    style: 'currency',
    currency: 'USD',
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  }).format(signed);
}

// Render a micro-USD decimal string as a localized USD amount with FOUR
// fractional digits — the format for a quote's per-component BREAKDOWN rows and
// its per-record cost, so the column is digit-aligned and visibly reconciles
// (network + storage + service = total), even when a row is exactly zero
// (`$0.0000`). An amount that is not zero and would look like it is shown to the last
// micro-dollar: nobody agrees to pay "nothing" by it. A mixed 2-vs-4-decimal column reads like broken arithmetic, so a
// cost that is shown next to a breakdown uses this, while the account BALANCE
// stays on the two-decimal `formatUsdMicros`. Rounding is exact on BigInt (to
// the nearest ten-thousandth of a dollar) before the already-rounded value
// crosses to `Number` for locale formatting; a malformed input is returned
// unchanged rather than throwing.
export function formatUsdBreakdownMicros(micros: string, locale: string): string {
  let value: bigint;
  try {
    value = BigInt(micros);
  } catch {
    return micros;
  }
  const negative = value < 0n;
  const abs = negative ? -value : value;
  // Nearest-ten-thousandth rounding (half up) on BigInt keeps the whole
  // computation exact; the result is an integer count of ten-thousandths.
  const totalUnits = (abs + HALF_TEN_THOUSANDTH) / MICROS_PER_TEN_THOUSANDTH;
  const isTiny = totalUnits === 0n && abs > 0n;
  const dollars = isTiny ? Number(abs) / 1_000_000 : Number(totalUnits) / 10_000;
  const signed = negative ? -dollars : dollars;
  const digits = isTiny ? 6 : 4;
  return new Intl.NumberFormat(locale, {
    style: 'currency',
    currency: 'USD',
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(signed);
}

// Reconcile a money total with its displayed components at the four-decimal
// display precision, by largest remainder: round the total once to the display
// unit (a ten-thousandth of a dollar), floor each part to the same unit, then
// hand the leftover units (the rounding residue) to the parts with the largest
// remainders, ties broken by position, so the apportionment is deterministic.
// Rounding each part independently can visibly break the arithmetic (two parts of
// 50 micros each show as $0.0001 while their 100-micro sum shows as $0.0001 too);
// apportioned parts always sum, digit for digit, to the displayed total.
//
// All arithmetic stays on BigInt micros. The returned strings are micros
// snapped to the display unit, but for an amount too small for one, so
// `formatUsdBreakdownMicros` renders them verbatim; no caller ever does float math on them. Returns null (caller
// falls back to independent rounding) when an input is malformed or negative,
// or when the parts do NOT actually sum to the total within rounding residue:
// redistributing a genuine data inconsistency would fabricate reconciled
// numbers for a set that is not reconcilable, and a display helper must never
// invent money.
export function apportionUsdBreakdownMicros(
  totalMicros: string,
  partsMicros: readonly string[],
): { total: string; parts: string[] } | null {
  let total: bigint;
  let parts: bigint[];
  try {
    total = BigInt(totalMicros);
    parts = partsMicros.map((p) => BigInt(p));
  } catch {
    return null;
  }
  if (total < 0n || parts.some((p) => p < 0n)) {
    return null;
  }
  // The parts must actually sum to the total, to within ONE display unit. A
  // caller may pass a total already snapped to the display grid against raw
  // parts (the quote panel apportions a record's raw breakdown against that
  // record's displayed amount), so legitimate inputs can differ by up to
  // 99 micros — never a full unit. A whole-unit gap is a genuine data
  // inconsistency; redistributing it would fabricate a visible display unit
  // for a set that is not reconcilable, so refuse instead (the caller falls
  // back to independent rounding).
  const partsSum = parts.reduce((acc, p) => acc + p, 0n);
  const gap = total - partsSum;
  if (gap >= MICROS_PER_TEN_THOUSANDTH || gap <= -MICROS_PER_TEN_THOUSANDTH) {
    return null;
  }
  // Half-up rounding of the total; floors + remainders per part, all in
  // display units (ten-thousandths of a dollar).
  const totalUnits = (total + HALF_TEN_THOUSANDTH) / MICROS_PER_TEN_THOUSANDTH;
  const floors = parts.map((p) => p / MICROS_PER_TEN_THOUSANDTH);
  const remainders = parts.map((p) => p % MICROS_PER_TEN_THOUSANDTH);
  const floorSum = floors.reduce((acc, f) => acc + f, 0n);
  const residue = totalUnits - floorSum;
  // Consistent sums leave a residue of 0..n display units (each part
  // contributes less than one unit of remainder). Anything outside that range
  // means the parts do not sum to the total: refuse rather than fabricate.
  if (residue < 0n || residue > BigInt(parts.length)) {
    return null;
  }
  // Largest remainder first; ties keep input order (Array.prototype.sort is
  // stable), so the first-listed part absorbs the residue on an exact tie.
  const order = parts
    .map((_, index) => index)
    .sort((a, b) =>
      remainders[b]! > remainders[a]! ? 1 : remainders[b]! < remainders[a]! ? -1 : 0,
    );
  const bumped = new Set(order.slice(0, Number(residue)));
  // What comes to no unit at all stays as it is: it costs something, and is not to be
  // shown as nothing. It is less than the last digit of the others, which still add up.
  const shown = (units: bigint, micros: bigint): string =>
    (units === 0n ? micros : units * MICROS_PER_TEN_THOUSANDTH).toString();
  return {
    total: shown(totalUnits, total),
    parts: floors.map((f, index) => shown(f + (bumped.has(index) ? 1n : 0n), parts[index]!)),
  };
}

// Is `balanceMicros` strictly below `costMicros`? Both are micro-USD decimal
// strings; the comparison is exact (BigInt), never a float divide. A malformed
// input fails OPEN (not insufficient) so a parse glitch never blocks a publish
// the user can actually afford — the gateway is the real overdraft authority.
export function isBelow(balanceMicros: string, costMicros: string): boolean {
  try {
    return BigInt(balanceMicros) < BigInt(costMicros);
  } catch {
    return false;
  }
}
