// The time of a row, as short as a mail client writes it: the hour for today, the day for
// this year, the whole date before that.

import { blockTimeSeconds } from './block-time';

export function formatRowTime(seconds: string | null, locale: string, now: Date): string | null {
  const value = blockTimeSeconds(seconds);
  if (value === null) return null;
  const then = new Date(value * 1000);
  const isSameYear = then.getFullYear() === now.getFullYear();
  const isToday =
    isSameYear && then.getMonth() === now.getMonth() && then.getDate() === now.getDate();
  if (isToday) return then.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' });
  if (isSameYear) return then.toLocaleDateString(locale, { day: 'numeric', month: 'short' });
  return then.toLocaleDateString(locale, { day: '2-digit', month: '2-digit', year: '2-digit' });
}
