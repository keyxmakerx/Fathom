// Verify as the design place holds it (ADR-0094): the counts store, the count open in the Scan sheet,
// and the offer a scanned label leaves behind ("Verify this rack", "Count it in IDF-2"). Held once, in
// DesignPlace, so a count started from Inventory, a rack's page or a scan is the same one.

import { useCallback, useMemo, useState } from 'react';

import type { CountView } from '../../api/counts';
import type { Document } from '../../document/model';
import { isNodeOfKind } from '../../document/model';
import { viewOfAll } from '../../document/view';
import { scanLink } from '../phone/scan';
import { isCountable, scopeLabel, type CountScope } from './classify';
import { isRefused, useCounts, type CountsStore } from './useCounts';

/** What a scanned label leaves on screen beside the page it opened. */
export interface VerifyOffer {
  /** What was scanned, in words: "R1", "Spares", "this closet". */
  title: string;
  /** A place the person may start a count of, if the label is for one. */
  scope: CountScope | null;
  /** The word for it in "Verify this …". */
  noun: 'rack' | 'store' | 'closet';
  /** The label text a one-tap "Count it in …" would post as the read; null for a door (the room is not in this design). */
  read: string | null;
}

export interface VerifyApi {
  store: CountsStore;
  canDraw: boolean;
  accountId: string | null;
  organisationId: string;
  designId: string;
  /** The count open in the sheet, or null. */
  active: CountView | null;
  /** Starts a count of `scope` (or picks up this person's own open count of it) and opens the sheet. Resolves to a refusal sentence, or null. */
  begin(scope: CountScope): Promise<string | null>;
  resume(count: CountView): void;
  close(): void;
  /** This person's newest open count, if they have one. */
  mine: CountView | null;
  offer: VerifyOffer | null;
  setOffer(offer: VerifyOffer | null): void;
}

export function useVerify(args: { organisationId: string; designId: string; accountId: string | null; canDraw: boolean }): VerifyApi {
  const { organisationId, designId, accountId, canDraw } = args;
  const store = useCounts(organisationId, designId);
  const [active, setActive] = useState<CountView | null>(null);
  const [offer, setOffer] = useState<VerifyOffer | null>(null);

  const mine = useMemo(
    () => store.list.filter((c) => c.state === 'open' && accountId !== null && c.startedBy === accountId).sort((a, b) => b.createdAt - a.createdAt)[0] ?? null,
    [store.list, accountId],
  );

  const begin = useCallback(
    async (scope: CountScope): Promise<string | null> => {
      const own = store.list.find((c) => c.state === 'open' && c.startedBy === accountId && c.scopeKind === scope.kind && c.scope === scope.id);
      if (own) {
        setActive(own);
        setOffer(null);
        return null;
      }
      const made = await store.start({ scopeKind: scope.kind, scope: scope.id });
      if (isRefused(made)) return made.refused;
      setActive(made);
      setOffer(null);
      return null;
    },
    [store, accountId],
  );
  const resume = useCallback((count: CountView) => {
    setActive(count);
    setOffer(null);
  }, []);
  const close = useCallback(() => {
    setActive(null);
    void store.refresh();
  }, [store]);

  return useMemo(
    () => ({ store, canDraw, accountId, organisationId, designId, active, begin, resume, close, mine, offer, setOffer }),
    [store, canDraw, accountId, organisationId, designId, active, begin, resume, close, mine, offer],
  );
}

/** The offer a scanned label leaves, or null when there is nothing to offer for it. */
export function offerFor(doc: Document, origin: string, designId: string, nodeId: string): VerifyOffer | null {
  const read = scanLink(origin, { designId, nodeId });
  if (isNodeOfKind(nodeId, 'Rack')) return { title: scopeLabel(doc, { kind: 'rack', id: nodeId }), scope: { kind: 'rack', id: nodeId }, noun: 'rack', read };
  if (isNodeOfKind(nodeId, 'Store')) return { title: scopeLabel(doc, { kind: 'store', id: nodeId }), scope: { kind: 'store', id: nodeId }, noun: 'store', read };
  // Anything else is only shown to a person who has a count open to put it in (VerifyOffer says nothing otherwise).
  return isCountable(nodeId) ? { title: 'Scanned', scope: null, noun: 'rack', read } : null;
}

/** A door label opened this closet's design: the count is of the whole design, its premises. */
export function offerForCloset(doc: Document): VerifyOffer | null {
  const premises = viewOfAll(doc, []).premisesId;
  if (premises === '') return null;
  return { title: scopeLabel(doc, { kind: 'site', id: premises }), scope: { kind: 'site', id: premises }, noun: 'closet', read: null };
}
