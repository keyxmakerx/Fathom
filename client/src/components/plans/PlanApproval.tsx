// A plan's approval (sign-off r102-plan-approval, migration 0072). Where the design's folder asks
// for plans to be approved before they start, the plan panel shows where this plan stands, who
// approved or sent it back, and the buttons this person may use: ask, approve, send back, or start
// in an emergency with a reason. An emergency start stays flagged until someone approves it after.
// Every approval is signed in this browser over the plan as this screen holds it.
import { useCallback, useContext, useEffect, useId, useRef, useState } from 'react';

import { approvalWords, askApproval, fetchApprovals, planDigest, signApproval, type ApprovalKind, type DesignApprovals, type Freeze, type PlanApproval } from '../../api/planApprovals';
import { freezeWarning, siteZone, stopWhy } from './planStopsModel';
import { toHex } from '../../crypto/bytes';
import { parseNodeId } from '../../document/model';
import type { Plan } from '../../document/plans';
import { WorkPlaceContext } from '../work/WorkFields';

export interface PlanApprovalState {
  /** The folder asks; false until the server has answered. */
  required: boolean;
  /** This plan as the server holds it, once saved. */
  entry: PlanApproval | undefined;
  names: Readonly<Record<string, string>>;
  /** The plan on this screen is the one the server judged (no save in flight). */
  inStep: boolean;
  /** Start is held back: the folder asks and this version of the plan is not approved, or a stop
   * holds it (ADR-0107) and it has no emergency start. */
  startHeld: boolean;
  /** Why a folder's stop holds this plan now (a freeze in force, or a clash where clashing work is
   * stopped), or null. */
  stopWhy: string | null;
  /** The freezes on the folder, and this plan's window in one, if it falls in one. */
  freezes: readonly Freeze[];
  freezeWarning: string | null;
  busy: boolean;
  error: string | null;
  /** Why this plan's approval could not be read just now, or null. Without it a failed read would
   * look exactly like a folder that does not ask for approval. */
  loadError: string | null;
  retry(): void;
  sign(kind: ApprovalKind, reason?: string): Promise<boolean>;
  ask(kind: 'ask' | 'send_back', note: string): Promise<boolean>;
}

/** The approval state of `plan`, asked again whenever what the plan says, or its stage, changes. */
export function usePlanApproval(plan: Plan, sureClashes = 0): PlanApprovalState | null {
  const place = useContext(WorkPlaceContext);
  const [got, setGot] = useState<DesignApprovals | null>(null);
  const [digest, setDigest] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [digestError, setDigestError] = useState<string | null>(null);
  const [fetchError, setFetchError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const organisation = place?.organisationId;
  const design = place?.designId;
  const doc = place?.doc ?? null;
  const ulid = parseNodeId(plan.id).ulid;

  useEffect(() => {
    if (doc == null) return undefined;
    let cancelled = false;
    planDigest(doc, plan.id)
      .then((d) => {
        if (cancelled) return;
        setDigest(toHex(d));
        setDigestError(null);
      })
      .catch((e: unknown) => {
        if (!cancelled) setDigestError(`Could not read this plan to check its approval: ${messageOf(e)}`);
      });
    return () => {
      cancelled = true;
    };
  }, [doc, plan.id, attempt]);

  const load = useCallback(() => {
    if (organisation == null || design == null) return Promise.resolve();
    return fetchApprovals(organisation, design)
      .then((g) => {
        setGot(g);
        setFetchError(null);
      })
      .catch((e: unknown) => setFetchError(`Could not get this plan's approval from the server: ${messageOf(e)}`));
  }, [organisation, design]);

  // Asked again when the plan's words or stage change: the server judges the saved plan, a moment
  // after this screen changed it, so a second ask follows the first.
  useEffect(() => {
    void load();
    const again = window.setTimeout(() => void load(), 1500);
    return () => window.clearTimeout(again);
  }, [load, digest, plan.stage]);

  if (place == null || doc == null) return null;
  const entry = got?.plans.find((p) => p.plan === ulid);
  const required = got?.required ?? false;
  const inStep = entry != null && digest != null && entry.digest === digest;
  const emergency = inStep && (entry?.approvals.some((a) => a.kind === 'emergency' && a.current) ?? false);
  const freezes = got?.freezes ?? [];
  const stopped = plan.stage === 'planned' && !emergency ? stopWhy(got?.stops ?? false, freezes, sureClashes, Math.floor(Date.now() / 1000)) : null;
  const run = async (what: () => Promise<unknown>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await what();
      await load();
      return true;
    } catch (e) {
      setError(messageOf(e));
      return false;
    } finally {
      setBusy(false);
    }
  };
  return {
    required,
    entry,
    names: got?.names ?? {},
    inStep,
    startHeld: (required && plan.stage === 'planned' && !(inStep && entry?.approved)) || stopped != null,
    stopWhy: stopped,
    freezes,
    freezeWarning: plan.stage === 'planned' ? freezeWarning(plan.windowStart, plan.windowEnd, siteZone(doc), freezes) : null,
    busy,
    error,
    loadError: fetchError ?? digestError,
    retry: () => {
      setAttempt((a) => a + 1);
      void load();
    },
    sign: (kind, reason = '') => (organisation && design ? run(() => signApproval(organisation, design, doc, plan.id, kind, reason)) : Promise.resolve(false)),
    ask: (kind, note) => (organisation && design ? run(() => askApproval(organisation, design, plan.id, kind, note)) : Promise.resolve(false)),
  };
}

const messageOf = (e: unknown): string => (e instanceof Error ? e.message : String(e));

const when = (at: number): string => new Date(at * 1000).toLocaleString('en-GB', { dateStyle: 'medium', timeStyle: 'short' });

const KIND_WORDS: Record<ApprovalKind, string> = {
  before: 'Approved',
  emergency: 'Started in an emergency',
  after: 'Approved after the emergency',
};

/** The approval section in Plan mode. Nothing when the folder does not ask and nothing is flagged. */
export function PlanApprovalSection({ state, canEdit, onEmergencyStarted }: { state: PlanApprovalState | null; canEdit: boolean; onEmergencyStarted: () => void }) {
  const [form, setForm] = useState<null | 'ask' | 'send_back' | 'emergency'>(null);
  const [text, setText] = useState('');
  const id = useId();
  const field = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (form != null) field.current?.focus();
  }, [form]);
  if (state == null) return null;
  if (!state.required && state.stopWhy == null) return state.loadError ? <ApprovalUnread state={state} /> : null;
  const { entry, names } = state;
  const name = (account: string) => names[account] ?? 'Someone';
  const words = state.required ? (approvalWords(true, entry) ?? 'Needs approval') : 'Held';
  const lines = [
    ...(entry?.approvals ?? []).filter((a) => a.current || a.kind !== 'before').map((a) => ({ at: a.at, key: `a${a.at}${a.by}`, text: `${KIND_WORDS[a.kind]} by ${name(a.by)} · ${when(a.at)}`, quote: a.reason })),
    ...(entry?.asks ?? []).filter((a) => a.current).map((a) => ({ at: a.at, key: `k${a.at}${a.by}`, text: `${a.kind === 'ask' ? 'Asked for approval' : 'Sent back'} by ${name(a.by)} · ${when(a.at)}`, quote: a.note })),
  ].sort((x, y) => x.at - y.at);
  const approved = state.inStep && entry?.approved === true;
  const close = () => {
    setForm(null);
    setText('');
  };
  const submit = async () => {
    if (form == null) return;
    const t = text.trim();
    const ok =
      form === 'emergency'
        ? await state.sign('emergency', t)
        : await state.ask(form, t);
    if (ok) {
      if (form === 'emergency') onEmergencyStarted();
      close();
    }
  };
  const need = form === 'send_back' || form === 'emergency';
  return (
    <section className="plans-approval" aria-labelledby={`${id}-h`} data-testid="plans-approval">
      <h3 className="plans-label" id={`${id}-h`}>
        {state.required ? 'Approval' : 'Before it starts'}
      </h3>
      <p className={`plans-approval__state${approved ? ' plans-approval__state--ok' : ''}`} data-testid="plans-approval-state">
        {state.inStep || entry == null ? words : 'Saving the latest change…'}
      </p>
      {lines.length > 0 && (
        <ul className="plans-approval__lines">
          {lines.map((l) => (
            <li key={l.key}>
              {l.text}
              {l.quote !== '' && <q className="plans-approval__quote">{l.quote}</q>}
            </li>
          ))}
        </ul>
      )}
      {state.required && <p className="plans-note">This folder asks for plans to be approved before they start. Any change to the plan after it is approved needs approving again.</p>}
      {state.stopWhy && (
        <p className="plans-note" data-testid="plans-stop-why">
          {state.stopWhy}
        </p>
      )}
      {form == null ? (
        <p className="plans-step__actions">
          {state.required && entry?.mayApprove && state.inStep && (
            <button type="button" className="btn btn-main" disabled={state.busy} onClick={() => void state.sign('before')} data-testid="plans-approve">
              Approve
            </button>
          )}
          {state.required && entry?.maySendBack && state.inStep && (
            <button type="button" className="btn" disabled={state.busy} onClick={() => setForm('send_back')}>
              Send back…
            </button>
          )}
          {state.required && canEdit && !approved && !entry?.mayApprove && (
            <button type="button" className="btn" disabled={state.busy || !state.inStep} onClick={() => setForm('ask')} data-testid="plans-ask">
              Ask for approval
            </button>
          )}
          {entry?.mayEmergency && state.inStep && (!approved || state.stopWhy != null) && (
            <button type="button" className="btn btn-danger" disabled={state.busy} onClick={() => setForm('emergency')} data-testid="plans-emergency">
              Emergency start…
            </button>
          )}
        </p>
      ) : (
        <form
          className="plans-form"
          aria-label={form === 'emergency' ? 'Start in an emergency' : form === 'send_back' ? 'Send the plan back' : 'Ask for approval'}
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <label className="plans-label" htmlFor={`${id}-t`}>
            {form === 'emergency' ? 'Why it cannot wait' : form === 'send_back' ? 'What needs changing' : 'A note for the approver (optional)'}
          </label>
          <textarea
            ref={field}
            id={`${id}-t`}
            rows={form === 'emergency' ? 2 : 3}
            maxLength={form === 'emergency' ? 500 : 1000}
            value={text}
            onChange={(e) => setText(form === 'emergency' ? e.currentTarget.value.replace(/[\r\n]+/g, ' ') : e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') close();
            }}
          />
          {form === 'emergency' && (
            <p className="plans-note">The work starts now. The plan stays flagged until a lead, a supervisor or a Steward approves it after.</p>
          )}
          <p className="plans-step__actions">
            <button type="submit" className={`btn${form === 'emergency' ? ' btn-danger' : ' btn-main'}`} disabled={state.busy || (need && text.trim() === '')}>
              {form === 'emergency' ? 'Start now' : form === 'send_back' ? 'Send back' : 'Ask'}
            </button>
            <button type="button" className="btn" onClick={close}>
              Cancel
            </button>
          </p>
        </form>
      )}
      {state.loadError && <ApprovalUnread state={state} inline />}
      {state.error && (
        <p className="plans-notice" role="alert">
          {state.error}
        </p>
      )}
    </section>
  );
}

/** A read of the approval failed: say so, with a way to ask again, rather than show nothing. Alone
 * it stands in for the whole section, since until the server answers no one knows if the folder
 * asks for approval. */
function ApprovalUnread({ state, inline = false }: { state: PlanApprovalState; inline?: boolean }) {
  const line = (
    <p className="plans-notice" role="alert" data-testid="plans-approval-unread">
      {state.loadError}{' '}
      <button type="button" className="btn" onClick={state.retry}>
        Try again
      </button>
    </p>
  );
  if (inline) return line;
  return (
    <section className="plans-approval" aria-label="Approval" data-testid="plans-approval">
      <h3 className="plans-label">Approval</h3>
      {line}
    </section>
  );
}

/** Under way after an emergency start: who started it and why, until someone approves it after. */
export function EmergencyFlag({ state }: { state: PlanApprovalState | null }) {
  if (state == null || state.entry == null || !state.entry.flagged) return null;
  const start = [...state.entry.approvals].reverse().find((a) => a.kind === 'emergency');
  const who = start ? (state.names[start.by] ?? 'Someone') : 'Someone';
  return (
    <section className="plans-approval plans-approval--flag" role="status" data-testid="plans-emergency-flag">
      <p className="plans-approval__state">Started in an emergency by {who}. Needs approval after.</p>
      {start && start.reason !== '' && <q className="plans-approval__quote">{start.reason}</q>}
      {state.entry.mayApproveAfter && (
        <p className="plans-step__actions">
          <button type="button" className="btn btn-main" disabled={state.busy} onClick={() => void state.sign('after')} data-testid="plans-approve-after">
            Approve after the fact
          </button>
        </p>
      )}
      {state.error && (
        <p className="plans-notice" role="alert">
          {state.error}
        </p>
      )}
    </section>
  );
}

/** A planned window that falls in a change freeze (ADR-0107 §3): said before the freeze, so the
 * work moves rather than stops. */
export function FreezeWarning({ state }: { state: PlanApprovalState | null }) {
  if (state?.freezeWarning == null) return null;
  return (
    <p className="plans-notice" role="status" data-testid="plans-freeze-warning">
      {state.freezeWarning}
    </p>
  );
}
