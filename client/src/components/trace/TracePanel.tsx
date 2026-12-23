// The path panel (mockups/r4-path-a.png): from -> to, the flow, then the hops numbered, a firewall hop listing
// every policy it reads in order with this flow's match state. Ink only; a row that could affect the flow takes
// a heavier rule and the words "could affect". Never a verdict.
import { useEffect, useRef, useState } from 'react';
import type { JSX } from 'react';

import type { TraceHop, TracePolicy } from '../../engine/engine';
import { Glossed } from '../learn/Glossed';
import { endLine, hiddenCount, readingAs, untiedStop, visiblePolicies } from './traceModel';
import { hopPhase } from './tracePlayback';
import { useTraceRevealed } from './traceStore';
import { openElsewhere } from '../../api/estate';
import type { TraceController } from './useTraceController';
import type { Elsewhere } from './traceElsewhere';
import { PanelHead } from '../shell/PanelHead';
import { TraceMembers } from './TraceMembers';
import { TraceSteps } from './TraceSteps';
import { canStep } from './traceSteps';
import { ThingName } from '../shell/ThingName';
import './trace.css';
import { reducedMotion } from '../../util/motion';

const FLOW_HINT = 'Write it as TCP 445 or UDP 53.';

function WhyCard({ lines, onClose }: { lines: string[]; onClose: () => void }): JSX.Element {
  return (
    <div className="trace-why" role="note" data-testid="trace-why">
      {lines.filter((l) => l !== '').map((l) => (
        <p key={l}>
          <Glossed text={l} />
        </p>
      ))}
      <button type="button" className="trace-link" onClick={onClose}>
        Close
      </button>
    </div>
  );
}

function PolicyRow({ p }: { p: TracePolicy }): JSX.Element {
  const [why, setWhy] = useState(false);
  const affect = p.couldAffect;
  return (
    <li className={`trace-policy${affect ? ' trace-policy--affect' : ''}`} data-testid="trace-policy" data-state={p.state}>
      <span className="trace-policy__line">
        <span className="trace-policy__ord">#{Number(p.ordinal) + 1}</span> {p.name} <span className="trace-muted">· {p.action}</span>
        <span className="trace-policy__state"> · {affect ? `could affect: ${p.state}` : p.state}</span>
      </span>
      <button type="button" className="trace-link" aria-expanded={why} aria-label={`Why: ${p.name}`} onClick={() => setWhy((w) => !w)}>
        Why?
      </button>
      {why && <WhyCard lines={[p.reason]} onClose={() => setWhy(false)} />}
    </li>
  );
}

/** #444 option A: what a step at an HA pair says about its units. Which one is active is state
 * Fathom doesn't record, so the step names the pair and neither unit. */
export function pairNote(units: readonly string[]): string {
  const two = units.length === 2;
  const named = two ? `${units[0]} or ${units[1]}` : `any of ${units.join(', ')}`;
  return `An HA pair. Fathom doesn't record which unit is active, so this step names the pair, not ${named}. The steps after it are the same through ${two ? 'either unit' : 'any of them'}.`;
}

/** One hop. `stepped` is the step-through card's: the reason is written out under the hop, not behind Why?. */
function Hop({ hop, only, phase, stepped = false }: { hop: TraceHop; only: boolean; phase: 'done' | 'now' | 'later' | null; stepped?: boolean }): JSX.Element {
  const [why, setWhy] = useState(false);
  const row = useRef<HTMLLIElement>(null);
  // The row being played scrolls into view if the list is longer than the panel.
  useEffect(() => {
    if (phase === 'now') row.current?.scrollIntoView?.({ block: 'nearest' });
  }, [phase]);
  const placed = visiblePolicies(hop.policies, only);
  const unplaced = visiblePolicies(hop.unplaced, only);
  const hidden = hiddenCount(hop, only);
  const pair = hop.pair ?? [];
  return (
    <li ref={row} className={`trace-hop trace-hop--${hop.kind}${phase != null ? ` trace-hop--${phase}` : ''}`} data-testid="trace-hop" data-kind={hop.kind}>
      <div className="trace-hop__head">
        {hop.kind !== 'stop' && <span className="trace-hop__n">{hop.n}</span>}
        <span className="trace-hop__title">
          <ThingName ids={hop.nodes}>{hop.title}</ThingName>
        </span>
        {pair.length > 0 && <span className="trace-hop__tag">HA pair</span>}
        {hop.scope !== '' && <span className="trace-muted"> · {hop.scope}{placed.length > 0 ? ' reads, in order:' : ''}</span>}
      </div>
      {pair.length > 0 && (stepped || !hop.pairSaid) && (
        <p className="trace-hop__detail trace-hop__pair" data-testid="trace-pair">
          {pairNote(pair)}
        </p>
      )}
      {hop.detail.map((d) => (
        <p key={d} className="trace-hop__detail">
          <Glossed text={d} />
        </p>
      ))}
      {placed.length > 0 && (
        <ol className="trace-policies" aria-label="Policies, in the order the device reads them">
          {placed.map((p) => (
            <PolicyRow key={p.id} p={p} />
          ))}
        </ol>
      )}
      {unplaced.length > 0 && (
        <>
          <p className="trace-hop__detail trace-muted">Not placed: {hop.unplacedWhy}.</p>
          <ol className="trace-policies">
            {unplaced.map((p) => (
              <PolicyRow key={p.id} p={p} />
            ))}
          </ol>
        </>
      )}
      {hidden > 0 && <p className="trace-hop__detail trace-muted">{hidden === 1 ? '1 row' : `${hidden} rows`} that don't match hidden.</p>}
      {stepped ? (
        <>
          {hop.why !== '' && (
            <p className="trace-hop__detail trace-hop__why" data-testid="trace-step-why">
              <Glossed text={hop.why} />
            </p>
          )}
          {hop.source !== '' && <p className="trace-hop__links trace-muted">Source: {hop.source}</p>}
        </>
      ) : (
        <>
          <p className="trace-hop__links">
            {hop.source !== '' && <span className="trace-muted">{hop.source}</span>}
            {hop.source !== '' && ' · '}
            <button type="button" className="trace-link" aria-expanded={why} aria-label={`Why: ${hop.title}`} onClick={() => setWhy((w) => !w)}>
              Why?
            </button>
          </p>
          {why && <WhyCard lines={[hop.why, hop.source !== '' ? `Source: ${hop.source}.` : '']} onClose={() => setWhy(false)} />}
        </>
      )}
    </li>
  );
}

/** A link to another site the trace's path crosses (ADR-0079 decision 5): the panel offers to
 * open that design at the far port and carry on there. */
export interface TraceContinuation {
  label: string;
  far: { design: string; element: string };
}

export function TracePanel({
  controller,
  onTie,
  continueIn,
  elsewhere,
}: {
  controller: TraceController;
  onTie?: (deviceId: string) => void;
  continueIn?: TraceContinuation | null;
  /** Other designs that hold the address this trace did not reach (the estate index). */
  elsewhere?: Elsewhere | null;
}): JSX.Element | null {
  const [only, setOnly] = useState(false);
  const { from, result, query, target } = controller;
  const revealed = useTraceRevealed();
  if (from == null) return null;
  const untied = result != null && onTie != null ? untiedStop(result) : null;
  const reading = readingAs(query, target?.label ?? null);
  return (
    <aside
      className="trace-panel"
      aria-label="Path trace"
      data-testid="trace-panel"
      onKeyDown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          // The first Escape leaves the steps; the next closes the trace.
          if (controller.stepping != null) controller.stopSteps();
          else controller.close();
        }
      }}
    >
      <PanelHead name="Trace" onFold={controller.close} />
      <h3 className="trace-panel__title">
        <ThingName ids={[from.deviceId]}>{from.label}</ThingName> → {target != null ? <ThingName ids={[target.deviceId]}>{target.label}</ThingName> : result != null ? result.to : '…'}
      </h3>

      <label className="trace-field">
        <span className="trace-muted">To</span>
        <input
          type="text"
          className="trace-input"
          value={query}
          placeholder="A device or an address"
          onChange={(e) => controller.setQuery(e.target.value)}
          data-testid="trace-to"
          autoFocus
        />
      </label>
      {reading !== '' && (
        <p className="trace-muted trace-reading" data-testid="trace-reading">
          {reading}
        </p>
      )}
      {controller.suggestions.length > 0 && (
        <ul className="trace-suggest" aria-label="Devices">
          {controller.suggestions.map((s) => (
            <li key={s.deviceId}>
              <button type="button" className="trace-link" onClick={() => controller.pick(s)}>
                {s.label}
              </button>
            </li>
          ))}
        </ul>
      )}

      <label className="trace-field">
        <span className="trace-muted">Flow (optional)</span>
        <input
          type="text"
          className="trace-input"
          value={controller.flowText}
          placeholder="TCP 445"
          onChange={(e) => controller.setFlowText(e.target.value)}
          data-testid="trace-flow"
          aria-invalid={controller.flowBad}
          aria-describedby={controller.flowBad ? 'trace-flow-hint' : undefined}
        />
      </label>
      {controller.flowBad && (
        <p id="trace-flow-hint" className="trace-muted">
          {FLOW_HINT}
        </p>
      )}

      {controller.error !== '' && <p role="alert">The trace could not run. {controller.error}</p>}
      {result == null && controller.error === '' && controller.pending && <p className="trace-muted">Tracing…</p>}

      {result != null && (
        <>
          <label className="trace-only">
            <input type="checkbox" checked={only} onChange={(e) => setOnly(e.target.checked)} data-testid="trace-only" /> Only what could affect this
          </label>
          {controller.stepping == null && (canStep(result) || (result.hops.length > 1 && !reducedMotion())) && (
            <p className="trace-actions">
              {canStep(result) && (
                <button type="button" className="trace-link" onClick={controller.startSteps} data-testid="trace-step-start">
                  Step through
                </button>
              )}
              {result.hops.length > 1 && !reducedMotion() && (
                <button type="button" className="trace-link trace-replay" onClick={controller.replay} data-testid="trace-replay">
                  Play again
                </button>
              )}
            </p>
          )}
          {controller.stepping != null ? (
            <TraceSteps controller={controller} result={result} Hop={Hop} only={only} toLabel={target?.label ?? null} />
          ) : (
            <>
              <ol className="trace-hops" data-testid="trace-hops">
                {result.hops.map((h, i) => (
                  <Hop key={h.n} hop={h} only={only} phase={hopPhase(i, revealed)} />
                ))}
              </ol>
              {result.stopped === '' && result.members.length === 0 && <p className="trace-end">{endLine(result, target?.label)}</p>}
              <TraceMembers members={result.members} from={result.hops[result.hops.length - 1]?.title ?? ''} Hop={Hop} only={only} />
            </>
          )}
          {continueIn != null && (
            <p className="trace-end" data-testid="trace-continue">
              The path leaves this site here ·{' '}
              <button type="button" className="trace-link" onClick={() => openElsewhere(continueIn.far.design, continueIn.far.element)}>
                Continue in {continueIn.label || 'the far site'}
              </button>
            </p>
          )}
          {continueIn == null && elsewhere != null && (
            <div className="trace-end" data-testid="trace-elsewhere">
              {elsewhere.hits.length === 0 ? (
                <p>No other site you can open holds {elsewhere.address} so far: {elsewhere.behind} {elsewhere.behind === 1 ? 'site is' : 'sites are'} still being brought up to date.</p>
              ) : (
                elsewhere.hits.map((h) => (
                  <p key={`${h.design}:${h.open}`}>
                    {elsewhere.address} is on {h.device} in {h.site} ·{' '}
                    <button type="button" className="trace-link" onClick={() => openElsewhere(h.design, h.open)}>
                      Open it there
                    </button>
                  </p>
                ))
              )}
            </div>
          )}
          {untied != null && (
            <p className="trace-end">
              Not tied to a port ·{' '}
              <button type="button" className="trace-link" onClick={() => onTie?.(untied)} data-testid="trace-tie">
                Tie ports
              </button>
            </p>
          )}
        </>
      )}
    </aside>
  );
}
