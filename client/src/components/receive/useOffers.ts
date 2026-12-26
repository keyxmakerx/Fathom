// The design's Unsorted entries made from purchases (ADR-0111 decision 7.5), fetched as the other
// entries are: when a design opens and whenever the window regains focus. Kept apart from them
// because they are answered by their own routes, and hold no photo, note or version.

import { useCallback, useEffect, useMemo, useState } from 'react';

import { discardOffer, fetchOffers, refusalSentence, type Offer } from '../../api/placing';

export interface OfferStore {
  list: readonly Offer[];
  refresh(): Promise<void>;
  /** Each back to waiting on its purchase. Answers why the first one refused was refused. */
  discard(entries: readonly string[]): Promise<{ refused: string; done: number } | { done: number }>;
}

export function useOffers(organisationId: string, designId: string | undefined): OfferStore {
  const [list, setList] = useState<readonly Offer[]>([]);

  const refresh = useCallback(async () => {
    if (!designId) return;
    try {
      setList(await fetchOffers(organisationId, designId));
    } catch {
      // Keep the last list; it is looked at again on the next focus.
    }
  }, [organisationId, designId]);

  useEffect(() => {
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener('focus', onFocus);
    return () => window.removeEventListener('focus', onFocus);
  }, [refresh]);

  return useMemo<OfferStore>(
    () => ({
      list,
      refresh,
      async discard(entries) {
        let done = 0;
        try {
          for (const entry of entries) {
            await discardOffer(organisationId, designId!, entry);
            done += 1;
          }
          return { done };
        } catch (e) {
          return { refused: refusalSentence(e), done };
        } finally {
          await refresh();
        }
      },
    }),
    [list, refresh, organisationId, designId],
  );
}
