// Step through (research-floor-walk, approved 11 Dec 2026): the trace panel's card for one hop at a time. Next and
// Back walk the hops, the canvas frames each one, and the card shows what the engine read there, the reason it
// gives, and the explainer that teaches the idea. A load balancer's pool offers each member's walk, in no order.
import { useEffect, useRef } from 'react';
import type { ComponentType, JSX } from 'react';

import type { TraceHop, TraceResult } from '../../engine/engine';
import { useLearn } from '../learn/context';
import { UnreviewedMark } from '../learn/LearnOverlay';
import { endLine } from './traceModel';
import { learnWords, stepExplainer, stepHeading, terseOf } from './traceSteps';
import type { TraceController } from './useTraceController';

type HopRow = ComponentType<{
  hop: TraceHop;
  only: boolean;
  phase: 'now';
  stepped: true;
}>;

/** The sentence under the last hop of a walk, or '' when the walk goes on. */
function walkEnd(result: TraceResult, c: NonNullable<TraceController['stepping']>, toLabel: string | null): string {
  const { step, at, steps } = c;
  const last = at.position === steps.length - 1;
  if (step.leg === 'main') return step.index === result.hops.length - 1 && result.members.length === 0 ? endLine(result, toLabel) : '';
  const m = result.members[step.member ?? -1];
  if (m == null) return '';
  if (step.leg === 'to' && step.index === m.to.hops.length - 1 && m.to.stopped !== '') return `Could not establish: ${m.to.stopped}`;
  if (last) return m.back.stopped !== '' ? `Could not establish: ${m.back.stopped}` : '';
  return '';
}

export function TraceSteps({ controller, result, Hop, only, toLabel }: { controller: TraceController; result: TraceResult; Hop: HopRow; only: boolean; toLabel: string | null }): JSX.Element | null {
  const learn = useLearn();
  const next = useRef<HTMLButtonElement>(null);
  const c = controller.stepping;
  // Next has the keyboard from the start, so Enter or Space walks on.
  useEffect(() => next.current?.focus(), []);
  if (c == null) return null;
  const { step, at, steps, modes } = c;
  const explainer = stepExplainer(step.hop, modes, learn?.explainers ?? []);
  const last = at.position === steps.length - 1;
  const atPool = step.leg === 'main' && step.index === result.hops.length - 1 && result.members.length > 0;
  const member = step.member == null ? null : result.members[step.member];
  const end = walkEnd(result, c, toLabel);
  // Each member is offered at the pool, and again once a member's reply has been walked.
  const offer = atPool || (member != null && last) ? result.members.map((m, i) => ({ m, i })).filter(({ i }) => i !== step.member) : [];
  return (
    <section
      className="trace-steps"
      aria-label="Step through"
      data-testid="trace-steps"
      onKeyDown={(e) => {
        if (e.target instanceof HTMLInputElement) return;
        if (e.key === 'ArrowRight' && !last) {
          e.preventDefault();
          controller.nextStep();
        } else if (e.key === 'ArrowLeft' && at.position > 0) {
          e.preventDefault();
          controller.backStep();
        }
      }}
    >
      <div className="trace-steps__head" aria-live="polite" data-testid="trace-step-heading">
        {stepHeading(result, step)}
      </div>
      {step.leg === 'back' && step.index === 0 && member != null && member.backNote !== '' && <p className="trace-hop__detail">{member.backNote}</p>}
      <ol className="trace-hops">
        <Hop hop={step.hop} only={only} phase="now" stepped />
      </ol>
      {explainer != null && (
        <div className="trace-steps__learn" data-testid="trace-step-learn">
          <p>{terseOf(explainer)}</p>
          <p>
            <button type="button" className="trace-link" onClick={() => learn?.openExplainer(explainer.id)}>
              {learnWords(explainer)} ›
            </button>{' '}
            <UnreviewedMark e={explainer} />
          </p>
        </div>
      )}
      {end !== '' && <p className="trace-end">{end}</p>}
      {offer.length > 0 && (
        <div className="trace-steps__members" data-testid="trace-step-members">
          <p className="trace-muted">{atPool ? 'The walk hands over to the pool here. Walk on to a member; they are in no order:' : 'Walk another member:'}</p>
          <ul className="trace-suggest">
            {offer.map(({ m, i }) => (
              <li key={`${m.label}:${i}`}>
                <button type="button" className="trace-link" onClick={() => controller.walkMember(i)}>
                  {m.label}
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}
      <div className="trace-steps__foot">
        <button type="button" className="trace-steps__show trace-link" onClick={controller.stopSteps} data-testid="trace-step-all">
          Show every hop
        </button>
        <button type="button" className="btn" onClick={controller.backStep} disabled={at.position === 0} data-testid="trace-step-back">
          Back
        </button>
        <button ref={next} type="button" className="btn-main" onClick={last ? controller.stopSteps : controller.nextStep} data-testid="trace-step-next">
          {last ? 'Done' : 'Next'}
        </button>
      </div>
    </section>
  );
}
