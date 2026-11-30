// What a scanned label leaves beside the page it opened (ADR-0094 decisions 2 and 9): "Verify this
// rack", and, for a person who already has a count open (the iPhone path: a label opened from the
// Camera app), "Count it in IDF-2" as one tap.

import { useMemo, useState } from 'react';

import type { Document } from '../../document/model';
import { makeCounter, scopeOf, tally, type CounterContext } from './classify';
import { postRead, seenOf } from './run';
import { isRefused } from './useCounts';
import type { VerifyApi } from './useVerify';
import './verify.css';

export function VerifyOffer({ api, doc, ctx }: { api: VerifyApi; doc: Document; ctx: CounterContext }) {
  const { offer, mine } = api;
  const [said, setSaid] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const scope = mine ? scopeOf(mine) : null;
  const counter = useMemo(() => (scope ? makeCounter(doc, scope, ctx) : null), [doc, scope?.id, scope?.kind, ctx.origin, ctx.designId]); // eslint-disable-line react-hooks/exhaustive-deps -- `scope` is derived from `mine`.
  if (offer === null) return null;
  const canCountIt = mine !== null && counter !== null && offer.read !== null;
  if (!canCountIt && offer.scope === null) return null;

  const countIt = async () => {
    if (!mine || !counter || offer.read === null) return;
    setBusy(true);
    setSaid(null);
    const got = await api.store.get(mine.id);
    const seen = isRefused(got) ? new Set<string>() : seenOf(got.scans ?? []);
    const out = await postRead(api.store, counter, mine, offer.read, seen);
    setBusy(false);
    if ('refused' in out) {
      setSaid(out.refused);
      return;
    }
    const t = tally(counter.expected, out.posted ? new Set([...seen, out.classified.key]) : seen);
    setSaid(`${out.row.words} ${t.seen} of ${t.of} seen in ${counter.label}.`);
  };

  return (
    <div className="verify-offer" role="region" aria-label="Verify" data-testid="verify-offer">
      <p className="verify-offer__say">
        {offer.title}
        {said === null && mine && scope && canCountIt ? <span className="verify-offer__muted"> · you are counting {counter?.label}</span> : null}
      </p>
      {said !== null ? (
        <p className="verify-offer__said" role="status" data-testid="verify-offer-said">
          {said}
        </p>
      ) : null}
      <div className="verify-offer__buttons">
        {canCountIt ? (
          <button type="button" className="verify-offer__go" disabled={busy} onClick={() => void countIt()}>
            Count it in {counter?.label}
          </button>
        ) : null}
        {offer.scope !== null ? (
          <button
            type="button"
            className={canCountIt ? undefined : 'verify-offer__go'}
            disabled={busy}
            onClick={() => {
              const scopeToCount = offer.scope;
              if (!scopeToCount) return;
              setBusy(true);
              void api.begin(scopeToCount).then((refused) => {
                setBusy(false);
                if (refused !== null) setSaid(refused);
              });
            }}
          >
            Verify this {offer.noun}
          </button>
        ) : null}
        <button type="button" onClick={() => api.setOffer(null)}>
          {said !== null ? 'Done' : 'Not now'}
        </button>
      </div>
    </div>
  );
}
