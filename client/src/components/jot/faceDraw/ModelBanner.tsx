// A placed box keeps the drawing it was placed with (d62, ADR-0101). When its model has a newer
// version, the opened box says so and offers "Update this box", "Update all" and "See what changes".
// A port the new drawing no longer has is named first, and the update waits for the person's choice.
import { useState, type JSX } from 'react';

import type { UpdatePlan } from '../../../document/faceMarks';
import './faceEditor.css';

export interface BannerUpdate {
  host: string;
  name: string;
  from: number;
  to: number;
  /** When the newer version was saved, seconds since 1970. */
  savedAt: number;
  /** Has a Steward vouched for the newer version? */
  signed: boolean;
  /** Other boxes in the design drawn from an older version of the same model. */
  others: number;
  /** What updating this box would change. */
  plan: UpdatePlan;
  /** What updating every box would take away, across them all. */
  removedAll: UpdatePlan['removed'];
  /** `removeGone` undefined only when nothing would be taken away. */
  onUpdate: (all: boolean, removeGone?: boolean) => void;
}

const list = (xs: readonly string[]) => (xs.length <= 6 ? xs.join(', ') : `${xs.slice(0, 6).join(', ')} and ${xs.length - 6} more`);

export function ModelBanner({ u }: { u: BannerUpdate }): JSX.Element {
  const [seeing, setSeeing] = useState(false);
  const [asking, setAsking] = useState<boolean | null>(null);
  const day = new Date(u.savedAt * 1000).toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
  const start = (all: boolean) => {
    const removed = all ? u.removedAll : u.plan.removed;
    if (removed.length > 0) setAsking(all);
    else u.onUpdate(all);
  };
  const gone = asking === null ? [] : asking ? u.removedAll : u.plan.removed;
  const cabled = gone.filter((r) => r.cabled).map((r) => r.label);
  return (
    <div className="model-banner" role="region" aria-label="Newer drawing" data-testid="model-banner" onPointerDown={(e) => e.stopPropagation()}>
      <p className="model-banner__head">{u.host}’s model has a newer drawing.</p>
      <p className="model-banner__body">
        {u.name} version {u.to} was saved on {day} and is {u.signed ? 'vouched for by a Steward' : 'unvouched: no Steward has signed it yet'}. {u.host} keeps the drawing it was placed with, version {u.from}, until you say so.
      </p>
      {asking === null ? (
        <div className="model-banner__row">
          <button type="button" className="btn btn-main btn-small" onClick={() => start(false)}>
            Update this box
          </button>
          {u.others > 0 && (
            <button type="button" className="btn btn-small" onClick={() => start(true)}>
              Update all {u.others + 1} boxes
            </button>
          )}
          <button type="button" className="btn btn-quiet btn-small" aria-expanded={seeing} onClick={() => setSeeing((s) => !s)}>
            See what changes
          </button>
        </div>
      ) : (
        <div className="model-banner__ask" role="group" aria-label="Ports the new drawing does not have">
          <p>
            The new drawing has no {list(gone.map((r) => r.label))}. Keep {gone.length === 1 ? 'it' : 'them'}, or take {gone.length === 1 ? 'it' : 'them'} off?
            {cabled.length > 0 && ` ${list(cabled)} ${cabled.length === 1 ? 'has a cable' : 'have cables'}: taken off, the cable stays with a loose end in Missing links.`}
          </p>
          <div className="model-banner__row">
            <button type="button" className="btn btn-main btn-small" onClick={() => (u.onUpdate(asking, false), setAsking(null))}>
              Keep {gone.length === 1 ? 'it' : 'them'}
            </button>
            <button type="button" className="btn btn-danger btn-small" onClick={() => (u.onUpdate(asking, true), setAsking(null))}>
              Take {gone.length === 1 ? 'it' : 'them'} off
            </button>
            <button type="button" className="btn btn-quiet btn-small" onClick={() => setAsking(null)}>
              Not now
            </button>
          </div>
        </div>
      )}
      {seeing && (
        <ul className="model-banner__changes" data-testid="model-banner-changes">
          {u.plan.moved.length > 0 && <li>Moves {list(u.plan.moved)}; each keeps its cable.</li>}
          {u.plan.added.length > 0 && <li>Adds {list(u.plan.added)}.</li>}
          {u.plan.removed.length > 0 && <li>Has no {list(u.plan.removed.map((r) => r.label))}: you choose whether they stay.</li>}
          {u.plan.marksBefore !== u.plan.marksAfter && (
            <li>
              Marks and bays: {u.plan.marksBefore} now, {u.plan.marksAfter} after.
            </li>
          )}
          {u.plan.moved.length + u.plan.added.length + u.plan.removed.length === 0 && u.plan.marksBefore === u.plan.marksAfter && <li>The marks are redrawn; every port stays where it is.</li>}
        </ul>
      )}
    </div>
  );
}
