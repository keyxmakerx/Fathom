// "Came from" on a spare's page and a device's page (ADR-0111 decision 6): the supplier, PO and
// slip it was received on, asked of Purchases and never written into the design. Someone without a
// Purchases level is shown nothing at all, not even a heading.

import { createContext, useContext, useEffect, useMemo, useState } from 'react';

import { fetchCameFrom, type CameFrom as Found } from '../../api/placing';
import { fetchPurchaseLevels, type Level } from '../../api/purchases';
import { dayWords, isoDay, purchaseName } from './model';
import './purchases.css';

export interface PurchaseAccess {
  organisationId: string;
  designId: string;
  /** The signed-in person's levels, asked once and only when something needs them. */
  levels(): Promise<Level[] | null>;
  onOpenPurchase?: (purchase: string) => void;
  /** A new purchase on Home for these models, not saved until the person saves it. */
  onStartOrder?: (lines: { model: string; quantity: number }[]) => void;
}

export const CameFromContext = createContext<PurchaseAccess | null>(null);

export function useCameFromAccess(
  organisationId: string,
  designId: string,
  onOpenPurchase?: (purchase: string) => void,
  onStartOrder?: PurchaseAccess['onStartOrder'],
): PurchaseAccess {
  const levels = useMemo(() => {
    let held: Promise<Level[] | null> | null = null;
    return () => {
      held ??= fetchPurchaseLevels(organisationId).catch(() => {
        held = null;
        return null;
      });
      return held;
    };
  }, [organisationId]);
  return useMemo(() => ({ organisationId, designId, levels, onOpenPurchase, onStartOrder }), [organisationId, designId, levels, onOpenPurchase, onStartOrder]);
}

/** `node`: a stock item, or a device's chassis. */
export function CameFrom({ node }: { node: string }) {
  const access = useContext(CameFromContext);
  const [found, setFound] = useState<{ node: string; from: Found } | null>(null);
  const organisationId = access?.organisationId;
  const designId = access?.designId;
  const levels = access?.levels;
  useEffect(() => {
    if (!organisationId || !designId || !levels) return;
    let live = true;
    void levels()
      .then((held) => (held && held.length > 0 ? fetchCameFrom(organisationId, designId, node) : null))
      .then(
        (from) => live && setFound(from ? { node, from } : null),
        () => live && setFound(null),
      );
    return () => {
      live = false;
    };
  }, [organisationId, designId, levels, node]);
  if (!access || found === null || found.node !== node) return null;
  const c = found.from;
  const facts: [string, string][] = [
    ['Supplier', c.supplier || 'Not said'],
    ['Purchase', purchaseName(c.poNumber)],
    ['Slip', c.slipNumber || 'No number'],
    ['Received', `${dayWords(isoDay(c.receivedAt))} by ${c.receivedByName || 'a former member'}`],
  ];
  return (
    <section className="came-from" data-testid="came-from" aria-label="Came from">
      <h3 className="came-from__head">Came from</h3>
      <dl className="came-from__facts">
        {facts.map(([term, value]) => (
          <div key={term}>
            <dt>{term}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {access.onOpenPurchase ? (
        <button type="button" className="came-from__open" onClick={() => access.onOpenPurchase!(c.purchase)}>
          Open the purchase
        </button>
      ) : null}
    </section>
  );
}
