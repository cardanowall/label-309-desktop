// What publishing costs, record by record, and what that is made of.

import { useEffect, useMemo, useState, type ReactElement } from 'react';
import { useLocale, useTranslations } from 'use-intl';

import type { OfferDto_Serialize, QuoteBreakdownDto } from '../../bindings';
import { groupByKem, type Kem } from '../../lib/recipients';
import { apportionUsdBreakdownMicros, formatUsdBreakdownMicros } from '../../lib/money';
import { secondsLeft, useComposeStore } from '../../stores/compose-store';
import { SchemeChip } from './scheme-chip';

interface PricedRecord {
  readonly amount: string;
  readonly breakdown: QuoteBreakdownDto | null;
}

// The offer in the digits that are shown. The total is rounded once, the prices of the
// records add up to it, and the parts of each to its price, digit for digit. Numbers that
// do not add up by more than the rounding are shown as they are.
export function shownPrices(offer: OfferDto_Serialize): {
  readonly total: string;
  readonly records: readonly PricedRecord[];
} {
  const top = apportionUsdBreakdownMicros(
    offer.price_usd_micros,
    offer.records.map((record) => record.price_usd_micros),
  );
  const records = offer.records.map((record, index) => {
    const amount = top?.parts[index] ?? record.price_usd_micros;
    const breakdown = record.breakdown ?? null;
    if (breakdown === null) return { amount, breakdown };
    const parts = apportionUsdBreakdownMicros(amount, [
      breakdown.network_usd_micros,
      breakdown.storage_usd_micros,
      breakdown.service_usd_micros,
    ])?.parts;
    if (parts === undefined) return { amount, breakdown };
    const [network, storage, service] = parts as [string, string, string];
    return {
      amount,
      breakdown: {
        network_usd_micros: network,
        storage_usd_micros: storage,
        service_usd_micros: service,
      },
    };
  });
  return { total: top?.total ?? offer.price_usd_micros, records };
}

function PartRow({
  label,
  micros,
  testId,
}: {
  readonly label: string;
  readonly micros: string;
  readonly testId: string;
}): ReactElement {
  const locale = useLocale();
  return (
    <tr className="text-muted-foreground">
      <th scope="row" className="py-0.5 pr-4 text-left font-normal">
        {label}
      </th>
      <td className="py-0.5 text-right tabular-nums" data-testid={testId}>
        {formatUsdBreakdownMicros(micros, locale)}
      </td>
    </tr>
  );
}

function RecordRows({
  record,
  kem,
  isAlone,
}: {
  readonly record: PricedRecord;
  readonly kem: Kem | null;
  readonly isAlone: boolean;
}): ReactElement {
  const t = useTranslations('compose');
  const locale = useLocale();
  const { amount, breakdown } = record;
  const parts = isAlone ? 'quote-breakdown' : `quote-breakdown-${kem}`;
  return (
    <tbody data-testid={isAlone ? undefined : `compose-quote-record-${kem}`}>
      {isAlone ? null : (
        <tr>
          <th scope="rowgroup" className="pt-2 pr-4 pb-0.5 text-left font-normal">
            {kem === null ? null : <SchemeChip kem={kem} />}
          </th>
          <td
            className="pt-2 pb-0.5 text-right tabular-nums"
            data-testid={`compose-quote-record-${kem}-amount`}
          >
            {formatUsdBreakdownMicros(amount, locale)}
          </td>
        </tr>
      )}
      {breakdown === null ? null : (
        <>
          <PartRow
            label={t('breakdownNetwork')}
            micros={breakdown.network_usd_micros}
            testId={`${parts}-network`}
          />
          <PartRow
            label={t('breakdownStorage')}
            micros={breakdown.storage_usd_micros}
            testId={`${parts}-storage`}
          />
          <PartRow
            label={t('breakdownService')}
            micros={breakdown.service_usd_micros}
            testId={`${parts}-service`}
          />
        </>
      )}
    </tbody>
  );
}

// For how long the price is good, as a clock.
function PriceClock(): ReactElement {
  const t = useTranslations('compose');
  const offeredAt = useComposeStore((s) => s.offeredAt);
  const [seconds, setSeconds] = useState(() => secondsLeft(useComposeStore.getState()));
  useEffect(() => {
    const tick = (): void => setSeconds(secondsLeft(useComposeStore.getState()));
    tick();
    const timer = setInterval(tick, 1000);
    return () => clearInterval(timer);
  }, [offeredAt]);
  const clock = [Math.floor(seconds / 60), seconds % 60]
    .map((part) => String(part).padStart(2, '0'))
    .join(':');
  return (
    <p className="text-xs text-muted-foreground tabular-nums" data-testid="compose-quote-ttl">
      {t('quoteExpiresIn', { clock })}
    </p>
  );
}

export function PriceTable({ offer }: { readonly offer: OfferDto_Serialize }): ReactElement {
  const t = useTranslations('compose');
  const locale = useLocale();
  const recipients = useComposeStore((s) => s.recipients);
  const schemePreference = useComposeStore((s) => s.schemePreference);
  // The records of an offer stand in the order of the schemes they are sealed with.
  const schemes = useMemo(
    () => groupByKem(recipients, schemePreference).map(({ kem }) => kem),
    [recipients, schemePreference],
  );
  const { total, records } = useMemo(() => shownPrices(offer), [offer]);
  return (
    <div className="flex flex-col gap-1.5">
      <table className="w-full text-sm text-foreground" data-testid="compose-price-table">
        {records.map((record, index) => (
          <RecordRows
            key={index}
            record={record}
            kem={schemes[index] ?? null}
            isAlone={records.length === 1}
          />
        ))}
        <tfoot>
          <tr className="font-semibold">
            <th scope="row" className="pt-2 pr-4 text-left font-semibold">
              {t('priceTotal')}
            </th>
            <td className="pt-2 text-right tabular-nums" data-testid="compose-confirm-total">
              {formatUsdBreakdownMicros(total, locale)}
            </td>
          </tr>
        </tfoot>
      </table>
      <PriceClock />
    </div>
  );
}
