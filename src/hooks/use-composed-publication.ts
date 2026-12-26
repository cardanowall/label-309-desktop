// What the form of the composer has become. What was paid for, or may be published, takes
// the place of the form until it is finished or given up: the same must not be published a
// second time beside it.

import { useEffect, useState } from 'react';

import type { PublicationDto_Serialize } from '../bindings';
import { useComposeStore, type PublishedRecord } from '../stores/compose-store';
import { usePublicationsStore } from '../stores/publications-store';

const RETRY_MS = 5000;

export type Composed =
  // The form, also while it is being published for the first time.
  | { readonly state: 'form' }
  | { readonly state: 'unfinished'; readonly publication: PublicationDto_Serialize }
  | { readonly state: 'finished'; readonly records: readonly PublishedRecord[] }
  // The core is about to say what became of it, or could not.
  | { readonly state: 'asking'; readonly hasFailed: boolean };

export function useComposedPublication(): Composed {
  const id = useComposeStore((s) => s.publicationId);
  const isInFlight = useComposeStore((s) => s.publishInFlight);
  const published = useComposeStore((s) => s.published);

  // Who comes back after it is finished finds a fresh form. How it gets on is shown in
  // Sent; here it would stay as it was when they left. Read once: one that is finished
  // while they are here stays until they leave.
  useEffect(() => {
    const { publicationId, published: records, reset } = useComposeStore.getState();
    const { ended } = usePublicationsStore.getState();
    // What was given up stays in the form.
    const isFinished =
      publicationId !== null && (records.length > 0 || (ended[publicationId] ?? null) !== null);
    if (isFinished) reset();
  }, []);

  const unfinished = usePublicationsStore((s) => s.unfinished.find((one) => one.id === id)) ?? null;
  // What came of it when the user continued it or gave it up.
  const ended = usePublicationsStore((s) => (id === null ? undefined : s.ended[id]));

  // Nothing was published of it: it is composed here again.
  const isFreeAgain = ended === null && unfinished === null;
  useEffect(() => {
    if (!isFreeAgain || id === null) return;
    const { refused } = usePublicationsStore.getState();
    useComposeStore.setState({ publicationId: null, publishError: refused[id] ?? null });
  }, [isFreeAgain, id]);

  // A draft may be of a publication that ended while the draft was opened.
  const isUnknown =
    id !== null &&
    !isInFlight &&
    unfinished === null &&
    ended === undefined &&
    published.length === 0;
  const learnEnd = usePublicationsStore((s) => s.learnEnd);
  const [hasFailed, setHasFailed] = useState(false);
  useEffect(() => {
    if (!isUnknown || id === null) return;
    let isOver = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ask = (): void => {
      void learnEnd(id).then((isKnown) => {
        if (isOver) return;
        setHasFailed(!isKnown);
        if (!isKnown) timer = setTimeout(ask, RETRY_MS);
      });
    };
    ask();
    return () => {
      isOver = true;
      clearTimeout(timer);
    };
  }, [isUnknown, id, learnEnd]);

  if (id === null || isInFlight || isFreeAgain) return { state: 'form' };
  if (unfinished !== null) return { state: 'unfinished', publication: unfinished };
  if (published.length > 0) return { state: 'finished', records: published };
  if (ended != null) {
    return { state: 'finished', records: ended.map((record) => ({ record, kem: null })) };
  }
  return { state: 'asking', hasFailed };
}
