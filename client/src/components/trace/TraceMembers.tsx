// A walk that ended on a load balancer's virtual address (ADR-0093): one walk per pool member under the
// pool hop, each with its reply. None is ranked or called the answer; the engine composes every line.
import type { ComponentType, JSX } from 'react';

import type { TraceHop, TraceMember, TraceWalk } from '../../engine/engine';

type HopRow = ComponentType<{ hop: TraceHop; only: boolean; phase: null }>;

/** "the walk ends there" or "could not establish", for a member's summary line. */
export function walkWord(w: TraceWalk): string {
  return w.stopped === '' ? 'the walk ends there' : 'could not establish';
}

function Walk({ walk, Hop, only }: { walk: TraceWalk; Hop: HopRow; only: boolean }): JSX.Element {
  return (
    <ol className="trace-hops">
      {walk.hops.map((h) => (
        <Hop key={h.n} hop={h} only={only} phase={null} />
      ))}
    </ol>
  );
}

export function TraceMembers({ members, from, Hop, only }: { members: readonly TraceMember[]; from: string; Hop: HopRow; only: boolean }): JSX.Element | null {
  if (members.length === 0) return null;
  return (
    <section className="trace-members" aria-label="Pool members" data-testid="trace-members">
      <div className="trace-members__head">Pool members · {members.length}</div>
      <p className="trace-muted trace-members__note">Each member walked from {from}, in no order. Any one of them may get this flow.</p>
      <ul className="trace-members__list">
        {members.map((m, i) => (
          <li key={`${m.label}:${i}`} className="trace-member" data-testid="trace-member">
            <details open={members.length === 1}>
              <summary className="trace-member__summary">
                <span className="trace-hop__title">{m.label}</span>
                <span className="trace-muted">
                  {' '}
                  · {walkWord(m.to)}
                  {m.to.stopped === '' && m.back.stopped !== '' ? ' · reply: could not establish' : ''}
                </span>
              </summary>
              <Walk walk={m.to} Hop={Hop} only={only} />
              <div className="trace-member__reply">Reply</div>
              {m.backNote !== '' && <p className="trace-hop__detail">{m.backNote}</p>}
              <Walk walk={m.back} Hop={Hop} only={only} />
            </details>
          </li>
        ))}
      </ul>
    </section>
  );
}
