// The "It's down" side panel (mockups r8-trouble-a-*): the device's chain as a checklist, nearest first. A step is
// answered OK / Not OK / Can't tell; the current one is open with its question, detail, a Why? card and a note;
// later ones are dimmed. Below: where the answers point, what else is affected, and Plan a fix / Save as an issue.
// Drawn in ink: the answers are the glyphs ✓ ✗ ? ○, never colours.
import { useContext, useEffect, useId, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent } from 'react';

import type { Answer, Issue } from '../../document/issues';
import { edgesOut } from '../../document/model';
import { isTypingTarget } from '../checks/checksModel';
import { dotWords } from '../found/status';
import { MonitorProblemContext, StatusDotsContext } from '../found/useFound';
import { Glossed } from '../learn/Glossed';
import { TypedSentence, isPasteInput, usePasteMark } from '../plans/PlanParts';
import { firstLine, progress } from '../plans/plansModel';
import { ANSWER_WORD, GLYPH, answerForKey, answered, headerText, planFixState, pointOf, whenText, type Draft, type DraftStepState } from './troubleModel';
import type { TroubleController } from './useTroubleController';
import '../plans/plans.css';
import { PanelHead } from '../shell/PanelHead';
import { ThingName } from '../shell/ThingName';
import './trouble.css';

const ANSWERS: readonly Answer[] = ['ok', 'not_ok', 'cant_tell'];
const KEY_OF: Record<string, string> = { ok: '1', not_ok: '2', cant_tell: '3' };

function Notice({ controller }: { controller: TroubleController }) {
  if (controller.notice == null) return null;
  return (
    <p className="trouble-notice" role="alert" data-testid="trouble-notice">
      {controller.notice}{' '}
      <button type="button" className="trouble-link" onClick={controller.clearNotice}>
        Dismiss
      </button>
    </p>
  );
}

function WhyCard({ step, onClose }: { step: { why: readonly string[]; question: string }; onClose: () => void }) {
  const ref = useRef<HTMLElement>(null);
  useEffect(() => {
    ref.current?.focus({ preventScroll: true });
    ref.current?.scrollIntoView?.({ block: 'nearest' });
  }, []);
  return (
    <section ref={ref} tabIndex={-1} className="trouble-why" aria-label="Why" data-testid="trouble-why">
      {step.why.map((w) => (
        <p key={w}>
          <Glossed text={w} />
        </p>
      ))}
      <button type="button" className="trouble-link" onClick={onClose}>
        Close
      </button>
    </section>
  );
}

function AnswerButtons({ step, index, controller }: { step: DraftStepState; index: number; controller: TroubleController }) {
  const group = useRef<HTMLDivElement>(null);
  const locked = !controller.canEdit;
  // Left and Right move between the three; Enter or Space answers (a button's own keys).
  const onKey = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft') return;
    const buttons = [...(group.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? [])];
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (at === -1) return;
    e.preventDefault();
    buttons[(at + (e.key === 'ArrowRight' ? 1 : buttons.length - 1)) % buttons.length]?.focus();
  };
  return (
    <div ref={group} className="trouble-answers" role="group" aria-label={`Answer step ${index + 1}`} onKeyDown={onKey}>
      {ANSWERS.map((a) => (
        <button
          key={a}
          type="button"
          className={`btn${a === 'cant_tell' ? ' btn-quiet' : ''}`}
          aria-pressed={step.answer === a}
          aria-keyshortcuts={KEY_OF[a]}
          disabled={locked}
          data-answer={a}
          onClick={() => controller.answer(index, a)}
        >
          {ANSWER_WORD[a]}
        </button>
      ))}
    </div>
  );
}

function Note({ step, index, controller }: { step: DraftStepState; index: number; controller: TroubleController }) {
  const id = useId();
  const paste = usePasteMark();
  const area = useRef<HTMLTextAreaElement>(null);
  const [open, setOpen] = useState(step.note !== '');
  const locked = !controller.canEdit;
  if (locked && step.note === '') return null;
  if (!open) {
    return (
      <button
        type="button"
        className="trouble-link trouble-add-note"
        onClick={() => {
          setOpen(true);
          requestAnimationFrame(() => area.current?.focus());
        }}
      >
        Add what you saw
      </button>
    );
  }
  return (
    <div className="trouble-note">
      <label htmlFor={id} className="trouble-label">
        What you saw (optional)
      </label>
      <textarea
        ref={area}
        id={id}
        className="trouble-input"
        value={step.note}
        disabled={locked}
        placeholder="Add what you saw…"
        autoFocus
        onChange={(e) => controller.setNote(index, e.target.value, paste.pasted || isPasteInput(e.nativeEvent as { inputType?: string }))}
        onInput={paste.onInput}
        onPaste={(e) => {
          paste.onPaste(e);
          controller.setNote(index, step.note, true);
        }}
        onBlur={() => {
          if (controller.draft?.savedId != null) void controller.saveNote(index);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            // The first Esc leaves the note; the next closes the card, then the panel.
            e.stopPropagation();
            (e.currentTarget.closest('li') as HTMLElement | null)?.focus();
          }
        }}
      />
      {!locked && <TypedSentence />}
    </div>
  );
}

function Step({ step, index, controller, onTie }: { step: DraftStepState; index: number; controller: TroubleController; onTie?: (deviceId: string) => void }) {
  const current = controller.focus === index;
  const li = useRef<HTMLLIElement>(null);
  const wasCurrent = useRef(current);
  // The step before this one was just answered: focus comes to the one now open, so the keys keep working.
  useEffect(() => {
    if (current && !wasCurrent.current) {
      const at = document.activeElement as HTMLElement | null;
      if (at == null || at === document.body || at.closest('.trouble-panel') != null) li.current?.focus({ preventScroll: true });
    }
    wasCurrent.current = current;
  }, [current]);
  const glyph = GLYPH[step.answer];
  const state = current ? 'current' : step.answer === 'unanswered' ? 'later' : 'answered';
  const whyOpen = controller.why === index;
  return (
    <li
      ref={li}
      tabIndex={-1}
      className={`trouble-step trouble-step--${state}`}
      data-testid="trouble-step"
      data-state={state}
      data-answer={step.answer}
      data-topic={step.topic}
      aria-current={current ? 'step' : undefined}
    >
      {current ? (
        <>
          <p className="trouble-step__title">
            <span className="trouble-step__no">{index + 1} ·</span> {step.question}{' '}
            <button type="button" className="trouble-link trouble-why-btn" aria-expanded={whyOpen} onClick={(e) => (whyOpen ? controller.closeWhy() : controller.openWhy(index, e.currentTarget))}>
              Why?
            </button>
          </p>
          {step.detail !== '' && <p className="trouble-step__detail">{step.detail}</p>}
          {step.how.length > 0 && (
            <div className="trouble-how" data-testid="trouble-how">
              <p className="trouble-how__label">How to check</p>
              {step.how.map((h) => (
                <p key={h}>
                  <Glossed text={h} />
                </p>
              ))}
            </div>
          )}
          {step.tie !== undefined && onTie && (
            <p className="trouble-step__detail">
              Not tied to a port ·{' '}
              <button type="button" className="trouble-link" onClick={() => onTie(step.tie!)} data-testid="trouble-tie">
                Tie ports
              </button>
            </p>
          )}
          {whyOpen && <WhyCard step={step} onClose={controller.closeWhy} />}
          <AnswerButtons step={step} index={index} controller={controller} />
          <Note step={step} index={index} controller={controller} />
        </>
      ) : (
        <>
          <div className="trouble-step__row">
            <button type="button" className="trouble-step__head" onClick={() => controller.focusStep(index)} aria-label={`Step ${index + 1}, ${ANSWER_WORD[step.answer]}: ${step.question}`}>
              <span className="trouble-glyph" aria-hidden="true">
                {glyph}
              </span>{' '}
              <span className="trouble-step__no">{index + 1} ·</span> {step.question}
            </button>
            <button
              type="button"
              className="trouble-link trouble-why-btn"
              aria-label={`Why? Step ${index + 1}`}
              onClick={(e) => {
                controller.focusStep(index);
                controller.openWhy(index, e.currentTarget);
              }}
            >
              Why?
            </button>
          </div>
          {step.note !== '' && <p className="trouble-step__noted">{step.note}</p>}
        </>
      )}
    </li>
  );
}

function PointBlock({ draft }: { draft: Draft }) {
  const p = pointOf(draft);
  if (p === null) return null;
  return (
    <section className="trouble-point" aria-label="Where your answers point" data-testid="trouble-point">
      <p className="trouble-point__sentence" aria-live="polite">
        {p.sentence} {p.note}
      </p>
      {p.tests.length > 0 && (
        <ul className="trouble-tests">
          {p.tests.map((t) => (
            <li key={t} className="trouble-test">
              {t}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function Footer({ draft, controller }: { draft: Draft; controller: TroubleController }) {
  const plan = planFixState(draft, controller.canEdit);
  const reasonId = useId();
  if (!controller.canEdit || answered(draft.steps) === 0) return null;
  return (
    <>
      <div className="trouble-footer">
        <button type="button" className="btn btn-main" aria-disabled={!plan.ok} aria-describedby={plan.ok ? undefined : reasonId} onClick={() => void controller.planAFix()} data-testid="trouble-plan">
          Plan a fix
        </button>
        {draft.savedId === null && (
          <button type="button" className="btn" onClick={() => void controller.save()} data-testid="trouble-save">
            Save as an issue
          </button>
        )}
      </div>
      {!plan.ok && (
        <p className="trouble-hint" id={reasonId}>
          {plan.reason}
        </p>
      )}
      {draft.savedId !== null ? (
        <p className="trouble-note-line" data-testid="trouble-saved">
          Saved to {draft.deviceName}'s history. Each answer now saves to it as you give it.{' '}
          <button type="button" className="trouble-link" onClick={() => void controller.markClosed().then((ok) => ok && controller.close(true))}>
            Mark closed
          </button>
        </p>
      ) : (
        <p className="trouble-note-line">Either way it is saved to {draft.deviceName}'s history. Until then, nothing is kept.</p>
      )}
    </>
  );
}

/** A plan under way on this device: the first thing to suspect (sign-off r105 "trouble" A). Its finished steps on
 * the device, newest first, so a cable cut ten minutes ago is at the top. */
function RunningHereBlock({ controller }: { controller: TroubleController }) {
  if (controller.runningHere.length === 0) return null;
  return (
    <section className="trouble-running" aria-label="A plan is running here" data-testid="trouble-running">
      {controller.runningHere.map(({ plan, steps }) => {
        const p = progress(plan);
        return (
          <div key={plan.id}>
            <p>
              <strong>A plan is running here.</strong>{' '}
              <button type="button" className="trouble-link" onClick={() => controller.openPlan(plan.id)}>
                {plan.title}
              </button>
              , step {p.at} of {p.total}.
            </p>
            {steps.length > 0 ? (
              <ul className="trouble-running__steps">
                {steps.map((st) => (
                  <li key={st.id}>
                    Step {st.label}
                    {st.state === 'went_differently' ? ' went differently' : ''}: {firstLine(st.change)}
                    {st.doneAt !== '' && <span className="trouble-hint"> · {whenText(st.doneAt)}</span>}
                  </li>
                ))}
              </ul>
            ) : (
              <p className="trouble-hint">No step on this device is marked yet.</p>
            )}
            {steps.length > 0 && <p className="trouble-hint">Check these first.</p>}
          </div>
        );
      })}
    </section>
  );
}

/** What the monitor says about this device, first, because it is the quickest thing to know (ADR-0115). It only says what
 * Prometheus and Alertmanager report and what Fathom's own plans expect; it never changes the answers below. */
function MonitorSaysBlock({ draft, controller }: { draft: Draft; controller: TroubleController }) {
  const dots = useContext(StatusDotsContext);
  const chassis = controller.doc ? edgesOut(controller.doc, draft.deviceId, 'HasChassis')[0]?.to : undefined;
  const dot = chassis ? dots?.get(chassis) : undefined;
  const why = useContext(MonitorProblemContext);
  if (!dot && why !== null) {
    return (
      <section className="trouble-monitor" aria-label="The monitor says" data-testid="trouble-monitor">
        <p className="trouble-hint">The monitor is not shown here: {why}.</p>
      </section>
    );
  }
  if (!dot || dot.stale || (dot.state === 'unknown' && (dot.notes?.length ?? 0) === 0)) return null;
  return (
    <section className="trouble-monitor" aria-label="The monitor says" data-testid="trouble-monitor">
      <p>
        <strong>The monitor says</strong> {dotWords(dot, Date.now())}
        {dot.error !== null ? `: ${dot.error}` : ''}.
      </p>
      {dot.notes?.map((n) => (
        <p key={n} className="trouble-hint">
          {n}
        </p>
      ))}
    </section>
  );
}

function DraftBody({ draft, controller, onTie }: { draft: Draft; controller: TroubleController; onTie?: (deviceId: string) => void }) {
  return (
    <>
      <MonitorSaysBlock draft={draft} controller={controller} />
      <RunningHereBlock controller={controller} />
      {draft.from != null && (
        <p className="trouble-hint" data-testid="trouble-from">
          From {draft.from.said}
        </p>
      )}
      <ol className="trouble-steps" data-testid="trouble-steps">
        {draft.steps.map((s, i) => (
          <Step key={`${draft.openedAt}|${i}`} step={s} index={i} controller={controller} onTie={onTie} />
        ))}
      </ol>
      <PointBlock draft={draft} />
      <Footer draft={draft} controller={controller} />
      <h3 className="trouble-label">Also affected</h3>
      {draft.affected.map((l) => (
        <p key={l} className="trouble-affected">
          {l}
        </p>
      ))}
    </>
  );
}

function SavedBody({ issue, controller }: { issue: Issue; controller: TroubleController }) {
  return (
    <>
      <p className="trouble-hint" data-testid="trouble-saved-head">
        Saved {whenText(issue.openedAt)}
        {issue.author !== '' ? ` by ${issue.author}` : ''} · {issue.stage}
        {issue.stage === 'open' && ` · ${answered(issue.steps)} of ${issue.steps.length} answered`}
      </p>
      <ol className="trouble-steps trouble-steps--saved">
        {issue.steps.map((s) => (
          <li key={s.id} className="trouble-step trouble-step--answered" data-testid="trouble-step" data-answer={s.answer}>
            <p className="trouble-step__head trouble-step__head--read">
              <span className="trouble-glyph" aria-hidden="true">
                {GLYPH[s.answer]}
              </span>{' '}
              <span className="trouble-step__no">{s.ordinal + 1} ·</span> {s.question} <span className="trouble-sr">{ANSWER_WORD[s.answer]}</span>
            </p>
            {s.detail !== '' && <p className="trouble-step__detail">{s.detail}</p>}
            {s.note !== '' && <p className="trouble-step__noted">{s.note}</p>}
          </li>
        ))}
      </ol>
      {issue.outcome !== '' && (
        <p className="trouble-point__sentence" data-testid="trouble-outcome">
          {issue.outcome}
        </p>
      )}
      {issue.stage === 'open' && controller.canEdit && (
        <p className="trouble-footer">
          <button type="button" className="btn btn-main" onClick={() => controller.continueIssue(issue.id)} data-testid="trouble-continue">
            {issue.steps.some((s) => s.answer === 'unanswered') ? 'Pick up where it stopped' : 'Change an answer'}
          </button>
          <button type="button" className="btn" onClick={() => void controller.markClosed()} data-testid="trouble-close-issue">
            Mark closed
          </button>
        </p>
      )}
    </>
  );
}

export function TroublePanel({
  controller,
  besideChecks,
  besidePlans = false,
  onTie,
}: {
  controller: TroubleController;
  besideChecks: boolean;
  besidePlans?: boolean;
  onTie?: (deviceId: string) => void;
}) {
  const { draft, viewing } = controller;
  const body = useRef<HTMLDivElement>(null);
  const first = useRef(true);
  // Opened with nothing holding focus: the open step takes it, so the keys work at once.
  useEffect(() => {
    if (!first.current) return;
    first.current = false;
    if (document.activeElement === document.body || document.activeElement == null) {
      const target = body.current?.querySelector<HTMLElement>('[aria-current="step"]') ?? body.current;
      target?.focus({ preventScroll: true });
    }
  }, []);
  // A saved issue picked up in a panel already open: the button that did it is gone, so the open step takes focus.
  const session = draft?.openedAt ?? null;
  const lastSession = useRef(session);
  useEffect(() => {
    if (session === lastSession.current) return;
    lastSession.current = session;
    const at = document.activeElement;
    if (session != null && (at == null || at === document.body || !at.isConnected)) {
      (body.current?.querySelector<HTMLElement>('[aria-current="step"]') ?? body.current)?.focus({ preventScroll: true });
    }
  }, [session]);
  // Folded with focus inside (Esc): the bar's Open button takes it, so focus is never left on the body.
  const openBtn = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!controller.panelOpen && (document.activeElement == null || document.activeElement === document.body)) openBtn.current?.focus();
  }, [controller.panelOpen]);
  // The open step closed on a Not OK: the card it held is gone, so the panel's body keeps focus.
  useEffect(() => {
    if (controller.focus === -1 && controller.panelOpen && (document.activeElement == null || document.activeElement === document.body)) body.current?.focus({ preventScroll: true });
  }, [controller.focus, controller.panelOpen]);
  // 1, 2, 3 answer the open step, anywhere in the panel but a typing field.
  const onKeyDown = (e: ReactKeyboardEvent<HTMLElement>) => {
    if (draft == null || !controller.canEdit || controller.focus < 0) return;
    if (e.ctrlKey || e.metaKey || e.altKey || isTypingTarget(e.target as HTMLElement)) return;
    // A key on a later row is not an answer to the open step.
    const row = (e.target as HTMLElement).closest('li');
    if (row != null && row.getAttribute('aria-current') !== 'step') return;
    const a = answerForKey(e.key);
    if (a === null) return;
    e.preventDefault();
    controller.answer(controller.focus, a);
  };
  const title = draft ? headerText(draft, controller.focus) : viewing ? `${viewing.title}` : '';
  const placed = `trouble-panel${besideChecks ? ' trouble-panel--beside-checks' : ''}${besidePlans ? ' trouble-panel--beside-plans' : ''}`;
  if (!controller.panelOpen) {
    return (
      <div className={`trouble-folded${besideChecks ? ' trouble-folded--beside-checks' : ''}${besidePlans ? ' trouble-folded--beside-plans' : ''}`} data-testid="trouble-folded">
        <button ref={openBtn} type="button" className="btn btn-main" onClick={() => controller.setPanelOpen(true)}>
          Open "{title}"
        </button>
        <button type="button" className="btn" onClick={() => controller.close()}>
          Stop
        </button>
      </div>
    );
  }
  return (
    <aside className={placed} aria-label="It's down" data-testid="trouble-panel" onKeyDown={onKeyDown}>
      <PanelHead
        name="It's down"
        onFold={() => controller.setPanelOpen(false)}
        rows={[{ label: 'Stop this', onSelect: () => controller.close(), testId: 'trouble-close' }]}
      />
      <div ref={body} tabIndex={-1} className="trouble-panel__body">
        <h3 className="trouble-panel__title" data-testid="trouble-title">
          <ThingName ids={draft ? [draft.deviceId] : []}>{title}</ThingName>
        </h3>
        <Notice controller={controller} />
        {controller.confirmingClose && (
          <p className="trouble-notice" role="alert" data-testid="trouble-confirm">
            Close without saving? Your answers are not kept.{' '}
            <button type="button" className="trouble-link" onClick={() => controller.close(true)}>
              Close anyway
            </button>{' '}
            <button type="button" className="trouble-link" onClick={controller.keepGoing}>
              Keep going
            </button>
          </p>
        )}
        {draft != null && <DraftBody draft={draft} controller={controller} onTie={onTie} />}
        {draft == null && viewing != null && <SavedBody issue={viewing} controller={controller} />}
      </div>
    </aside>
  );
}
