// The price of what is composed. It is asked for when the user pauses, and again when it is
// not good any more, without anything in the form being touched.

import { useCallback, useEffect } from 'react';

import { secondsLeft, useComposeStore } from '../stores/compose-store';

const PAUSE_MS = 400;
const RETRY_MS = 5000;

export function useComposerPrice({
  identityId,
  account,
  circumstances,
  isPriceable,
}: {
  readonly identityId: string | null;
  // The account of the gateway the user is shown.
  readonly account: string | null;
  // What a price is good for besides the contents. When that changes, also while the user
  // was elsewhere, the price is void.
  readonly circumstances: string;
  // Whether what is composed can have a price.
  readonly isPriceable: boolean;
}): {
  // The price that is there was asked for under other circumstances.
  readonly isOld: boolean;
  readonly ask: () => void;
} {
  const priced = useComposeStore((s) => s.priced);
  const pricedUnder = useComposeStore((s) => s.pricedUnder);
  const status = useComposeStore((s) => s.quoteStatus);
  const requestQuote = useComposeStore((s) => s.requestQuote);
  const invalidateQuote = useComposeStore((s) => s.invalidateQuote);

  const ask = useCallback((): void => {
    if (isPriceable && identityId !== null && account !== null) {
      void requestQuote(identityId, account, circumstances);
    }
  }, [isPriceable, identityId, account, circumstances, requestQuote]);

  const isOld = pricedUnder !== null && pricedUnder !== circumstances;
  useEffect(() => {
    if (isOld) invalidateQuote();
  }, [isOld, invalidateQuote]);

  // Whenever the last one was voided.
  useEffect(() => {
    if (useComposeStore.getState().offer !== null) return;
    const timer = setTimeout(ask, PAUSE_MS);
    return () => clearTimeout(timer);
  }, [ask, priced]);

  // When it is not good any more.
  useEffect(() => {
    if (status !== 'ready') return;
    const timer = setInterval(() => {
      if (secondsLeft(useComposeStore.getState()) === 0) ask();
    }, 1000);
    return () => clearInterval(timer);
  }, [status, ask]);

  // When there was none for a reason that passes by itself.
  useEffect(() => {
    if (status !== 'unavailable') return;
    const timer = setTimeout(ask, RETRY_MS);
    return () => clearTimeout(timer);
  }, [status, ask]);

  return { isOld, ask };
}
