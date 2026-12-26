// The notice after undoing a placing: one press puts the units back to waiting.

import { useCallback, useMemo, useRef, useState } from 'react';

import type { Document } from '../../document/model';
import { CloseButton } from '../ui/NavButtons';
import { plural } from '../../util/words.ts';
import type { PurchaseAccess } from './CameFrom';
import { mayPutBack, placedNodes, putAllBack, type Placed } from './putBack';
import '../design/liveNotices.css';

export type PutBackState =
  | { kind: 'offer'; units: Placed[]; refused: string | null; busy: boolean }
  | { kind: 'done'; count: number }
  | null;

export interface PutBackOffer {
  state: PutBackState;
  /** `batchId` was just undone. */
  undone(doc: Document, batchId: string): void;
  press(): void;
  dismiss(): void;
}

export function usePutBackOffer(access: PurchaseAccess): PutBackOffer {
  const [state, setState] = useState<PutBackState>(null);
  // A later press of Undo or Redo makes an answer still on its way stale.
  const turn = useRef(0);
  const { organisationId, designId, levels } = access;

  const undone = useCallback(
    (doc: Document, batchId: string) => {
      const mine = ++turn.current;
      const nodes = placedNodes(doc, batchId);
      setState(null);
      if (nodes.length === 0) return;
      void levels().then(async (held) => {
        if (!held || held.length === 0) return;
        const units = await mayPutBack(organisationId, designId, held, nodes);
        if (turn.current === mine && units.length > 0) setState({ kind: 'offer', units, refused: null, busy: false });
      });
    },
    [organisationId, designId, levels],
  );
  const dismiss = useCallback(() => {
    turn.current += 1;
    setState(null);
  }, []);
  const press = useCallback(() => {
    if (state?.kind !== 'offer' || state.busy) return;
    const mine = ++turn.current;
    setState({ ...state, busy: true, refused: null });
    void putAllBack(organisationId, state.units).then(({ done, refused }) => {
      if (turn.current !== mine) return;
      const left = state.units.filter((u) => !done.includes(u));
      if (left.length === 0) setState({ kind: 'done', count: done.length });
      else setState({ kind: 'offer', units: left, refused, busy: false });
    });
  }, [organisationId, state]);
  return useMemo(() => ({ state, undone, press, dismiss }), [state, undone, press, dismiss]);
}

/** `saving`: the undo has not reached the server yet, which refuses a unit still in the design. */
export function PutBackNotice({ offer, saving }: { offer: PutBackOffer; saving: boolean }) {
  const s = offer.state;
  if (s === null) return null;
  return (
    <div className="live-notices">
      <div className="live-notice live-notice--ink put-back-notice" role="status" data-testid="put-back-notice">
        {s.kind === 'done' ? (
          <span className="live-notice__text">
            {plural(s.count, 'item')} {s.count === 1 ? 'waits' : 'wait'} on the purchase again. Redo cannot bring {s.count === 1 ? 'it' : 'them'} back now.
          </span>
        ) : (
          <>
            <span className="live-notice__text">
              {plural(s.units.length, 'item')} from a purchase {s.units.length === 1 ? 'was' : 'were'} taken out. Redo brings {s.units.length === 1 ? 'it' : 'them'} back until put back to waiting. Was
              {s.units.length === 1 ? ' it' : ' any'} fitted, or thrown away? Then leave it as it is.
            </span>
            {s.refused ? (
              <span className="live-notice__text" role="alert">
                {s.refused}
              </span>
            ) : null}
          </>
        )}
        <span className="live-notice__buttons">
          {s.kind === 'offer' ? (
            <button type="button" className="live-notice__btn" disabled={s.busy || saving} onClick={offer.press}>
              {s.busy ? 'Putting back…' : saving ? 'Saving the undo…' : 'Put back to waiting'}
            </button>
          ) : null}
          <CloseButton className="live-notice__close" what="this notice" onClick={offer.dismiss} />
        </span>
      </div>
    </div>
  );
}
