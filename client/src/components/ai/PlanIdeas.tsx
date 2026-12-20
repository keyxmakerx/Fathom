// An AI's ideas for the IP plan (sign-off ai-ip-plan, look A, approved 2026-12-20): each one is a
// card with the AI's reason and what accepting does. An add shows the record; a change shows each
// field before and after (the old value struck, the new one in the plan colour); a release shows
// what it removes and what still uses it. A card is out of date when its record has moved on since
// the AI read it. Several ideas can be accepted at once: pick them, read the summary the server
// worked out (every one named, each with whether it applies), and confirm. All or nothing.

import { useEffect, useMemo, useState } from 'react';

import {
  decidePlanIdea,
  decidePlanIdeas,
  fetchIdeaDevices,
  MAX_BATCH,
  planIdeaDetails,
  planIdeaDiff,
  planIdeaHeadline,
  type BatchReport,
  type PlanIdea,
  type PlanIdeaUse,
} from '../../api/aiPlanIdeas';
import { ago } from '../../time';
import { plural } from '../../util/words.ts';
import { aiError, Info } from './parts';
import type { PlanIdeasState } from './AiIdeas';

/** The button that accepts an idea, in the words of what it does. */
export function acceptWords(idea: Pick<PlanIdea, 'action' | 'kind'>): string {
  if (idea.action === 'change') return 'Apply change';
  if (idea.action === 'release') return idea.kind === 'reservation' ? 'Release' : 'Remove';
  return 'Add to IP plan';
}

/** What a decided idea did, past tense, for the line after it. */
export function doneWords(idea: PlanIdea): string {
  const what = planIdeaHeadline(idea);
  if (idea.action === 'change') return `${what.replace(/^Change /, 'Changed ')}.`;
  if (idea.action === 'release') return `${what.replace(/^Release /, 'Released ').replace(/^Remove /, 'Removed ')}.`;
  return `${what.replace(/^Add /, 'Added ').replace(/^Reserve /, 'Reserved ')} to the IP plan.`;
}

/** The ideas "select all shown" picks: those waiting that are not out of date, the first
 * {@link MAX_BATCH}. */
export function selectableIdeas(open: readonly PlanIdea[], known?: ReadonlySet<string>): PlanIdea[] {
  // A release is offered only once what still uses it is known (`known` left out: not checked).
  return open.filter((i) => !i.stale && !i.needsSteward && (i.action !== 'release' || !known || known.has(i.id))).slice(0, MAX_BATCH);
}

/** What the panel knows of the devices that still use what each release would remove. */
export type DeviceUses = { status: 'loading' } | { status: 'error' } | { status: 'ready'; devices: PlanIdeaUse[] };

/** Ideas sent under one group label, in the order they were sent, for the people who read a
 * split or a renumbering as one thing. Ungrouped ideas are their own group of one. */
export function groupIdeas(open: readonly PlanIdea[]): { label: string; ideas: PlanIdea[] }[] {
  const out: { label: string; ideas: PlanIdea[] }[] = [];
  for (const idea of open) {
    const found = idea.group ? out.find((g) => g.label === idea.group) : undefined;
    if (found) found.ideas.push(idea);
    else out.push({ label: idea.group, ideas: [idea] });
  }
  return out;
}

function Diff({ idea }: { idea: PlanIdea }) {
  const rows = planIdeaDiff(idea);
  if (rows.length === 0) return null;
  return (
    <dl className="ai-diff" data-testid="ai-plan-diff">
      {rows.map((r) => (
        <div key={r.field} className="ai-diff__row">
          <dt>{r.label}</dt>
          <dd>
            {idea.action === 'release' ? (
              <span className="ai-diff__old">{r.before || '(empty)'}</span>
            ) : (
              <>
                <span className="ai-diff__old">{r.before || '(empty)'}</span>
                <span aria-hidden="true"> → </span>
                <span className="sr-only"> becomes </span>
                <span className="ai-diff__new">{r.after || '(cleared)'}</span>
              </>
            )}
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function Uses({ idea, found }: { idea: PlanIdea; found: DeviceUses | undefined }) {
  if (idea.action !== 'release' || idea.stale) return null;
  if (!found || found.status === 'loading') {
    return (
      <p className="ai-muted ai-uses" data-testid="ai-plan-uses-loading" role="status">
        Checking what still uses it…
      </p>
    );
  }
  if (found.status === 'error') {
    return (
      <p className="ai-stale" data-testid="ai-plan-uses-error" role="alert">
        Couldn’t check which devices still use it, so it can’t be removed from here yet. Reload to try again.
      </p>
    );
  }
  const uses = [...idea.uses, ...found.devices];
  if (uses.length === 0) {
    return (
      <p className="ai-muted ai-uses ai-uses--none" data-testid="ai-plan-uses">
        Nothing else in the plan or in a design you can open uses it.
      </p>
    );
  }
  return (
    <div className="ai-uses" data-testid="ai-plan-uses">
      <div className="ai-uses__h">Still uses it ({uses.length})</div>
      <ul>
        {uses.slice(0, 8).map((u, n) => (
          <li key={n}>
            <span className="ai-uses__what">{u.what === 'device' ? 'Device' : u.detail}</span> {u.label} <span className="ai-muted">{u.how}{u.what === 'device' && u.detail ? ` · ${u.detail}` : ''}</span>
          </li>
        ))}
      </ul>
      {uses.length > 8 && <p className="ai-muted">and {uses.length - 8} more.</p>}
    </div>
  );
}

/** The name of the VLAN group a VLAN idea waits for, when that group is still a waiting idea. */
export function waitingGroup(idea: Pick<PlanIdea, 'kind' | 'fields'>, open: readonly PlanIdea[]): string | undefined {
  const g = idea.kind === 'vlan' ? idea.fields.group : undefined;
  if (typeof g !== 'string' || !g.startsWith('idea:')) return undefined;
  const name = g.slice('idea:'.length);
  return open.some((i) => i.kind === 'vlan_group' && i.action === 'add' && i.fields.name === name) ? name : undefined;
}

/** What it takes to show one waiting idea: the card, with a tick when several can be accepted. */
function PlanIdeaCard({
  found,
  idea,
  canDraw,
  busy,
  picked,
  onPick,
  onDecide,
  waitsFor,
}: {
  /** The VLAN group this VLAN idea waits for, while that group is itself only an idea. */
  waitsFor?: string;
  found: DeviceUses | undefined;
  idea: PlanIdea;
  canDraw: boolean;
  busy: boolean;
  /** `null` when ticking is not on offer (a single idea, or out of date). */
  picked: boolean | null;
  onPick: (on: boolean) => void;
  onDecide: (verb: 'accept' | 'dismiss') => void;
}) {
  const details = idea.action === 'add' ? planIdeaDetails(idea) : [];
  return (
    <article className={`ai-idea ai-idea--plan${idea.stale ? ' ai-idea--stale' : ''}`} data-testid="ai-plan-idea" data-action={idea.action}>
      <div className="ai-idea__by">
        <span>
          AI idea · {idea.action === 'add' ? 'add' : idea.action === 'change' ? 'change' : 'release'} · from {idea.ownerName}’s connection
        </span>
        <span className="ai-idea__when">{ago(idea.createdAt)}</span>
      </div>
      <div className="ai-idea__title">
        {picked !== null && canDraw && (
          <label className="ai-pick">
            <input type="checkbox" checked={picked} onChange={(e) => onPick(e.target.checked)} aria-label={`Select: ${planIdeaHeadline(idea)}`} />
          </label>
        )}
        {planIdeaHeadline(idea)}
      </div>
      {idea.stale && (
        <p className="ai-stale" role="status" data-testid="ai-plan-stale">
          Out of date: the record changed after the AI looked at it, so this can’t be applied. Dismiss it; the AI can look again.
        </p>
      )}
      {waitsFor && (
        <p className="ai-muted" role="status" data-testid="ai-plan-waits-for-group">
          This VLAN goes in the group {waitsFor}, which isn’t made yet. Tick it with that group and choose Review selected to add them together.
        </p>
      )}
      {idea.needsSteward && (
        <p className="ai-stale" role="status" data-testid="ai-plan-needs-steward">
          Only a Steward can make a VLAN group. Ask one to accept this; until then the VLANs that go in it wait.
        </p>
      )}
      <Diff idea={idea} />
      {details.length > 0 && <p className="ai-muted ai-plan-ideas__details">{details.join(' · ')}</p>}
      <Uses idea={idea} found={found} />
      {idea.why && <p className="ai-body">{idea.why}</p>}
      {canDraw ? (
        <div className="ai-actions">
          <button type="button" className="ai-btn btn-main" disabled={busy || idea.stale || idea.needsSteward || !!waitsFor || (idea.action === 'release' && found?.status !== 'ready')} onClick={() => onDecide('accept')}>
            {acceptWords(idea)}
          </button>
          <button type="button" className="ai-btn" disabled={busy} onClick={() => onDecide('dismiss')}>
            Dismiss
          </button>
        </div>
      ) : (
        <p className="ai-muted">Someone who can plan addresses here accepts or dismisses it.</p>
      )}
    </article>
  );
}

const STATE_WORDS: Record<string, string> = { ok: 'Applies', stale: 'Out of date', refused: 'Refused', clash: 'Clashes', changed: 'Already decided' };

/** The summary of an accept-several: every idea picked, in the order they would be applied, with
 * whether it applies, and what stops the ones that don't. Nothing is hidden. */
function BatchReview({
  ideas,
  report,
  busy,
  onApply,
  onBack,
  onDropTrouble,
}: {
  ideas: readonly PlanIdea[];
  report: BatchReport;
  busy: boolean;
  onApply: () => void;
  onBack: () => void;
  onDropTrouble: () => void;
}) {
  const byId = new Map(ideas.map((i) => [i.id, i]));
  const trouble = report.items.filter((l) => l.state !== 'ok').length;
  return (
    <section className="ai-review" data-testid="ai-plan-review" aria-label="Accept several ideas at once">
      <h4 className="ai-review__h">
        {report.ok ? `Apply ${plural(ideas.length, 'change', 'changes')} at once` : `${plural(trouble, 'idea', 'ideas')} can’t be applied, so nothing is`}
      </h4>
      <p className="ai-muted">
        All or nothing, in one go. Each idea is recorded as its own change in your name, checked against the plan as the ones before it leave it.
      </p>
      <ol className="ai-review__list">
        {report.items.map((line) => {
          const idea = byId.get(line.id);
          if (!idea) return null;
          const rows = planIdeaDiff(idea);
          return (
            <li key={line.id} className={`ai-review__line ai-review__line--${line.state}`} data-testid="ai-plan-review-line" data-state={line.state}>
              <div className="ai-review__top">
                <span className="ai-review__what">{planIdeaHeadline(idea)}</span>
                <span className={`ai-badge ai-badge--${line.state}`}>{STATE_WORDS[line.state]}</span>
              </div>
              {rows.length > 0 && (
                <div className="ai-review__diff">
                  {rows.map((r) => (
                    <span key={r.field}>
                      {r.label}: <span className="ai-diff__old">{r.before || '(empty)'}</span>
                      {idea.action === 'change' && (
                        <>
                          {' → '}
                          <span className="ai-diff__new">{r.after || '(cleared)'}</span>
                        </>
                      )}{' '}
                    </span>
                  ))}
                </div>
              )}
              {idea.action === 'release' && idea.uses.length > 0 && <div className="ai-muted">Still used by {plural(idea.uses.length, 'record', 'records')} in the plan (devices are listed on the idea).</div>}
              {line.clashesWith.length > 0 ? (
                // One line: who it clashes with, and why, said once.
                <div className="ai-review__why">
                  Clashes with: {line.clashesWith.map((id) => (byId.get(id) ? planIdeaHeadline(byId.get(id) as PlanIdea) : 'another idea')).join('; ')}
                  {line.why ? ` (${line.why})` : ''}
                </div>
              ) : (
                line.state !== 'ok' && <div className="ai-review__why">{line.why}</div>
              )}
            </li>
          );
        })}
      </ol>
      <div className="ai-actions">
        <button type="button" className="ai-btn btn-main" disabled={busy || !report.ok} onClick={onApply} data-testid="ai-plan-apply-all">
          Apply all {ideas.length}
        </button>
        {!report.ok && trouble < ideas.length && (
          <button type="button" className="ai-btn" disabled={busy} onClick={onDropTrouble}>
            Leave out the {trouble} that can’t apply
          </button>
        )}
        <button type="button" className="ai-btn" disabled={busy} onClick={onBack}>
          Back
        </button>
      </div>
    </section>
  );
}

/** The IP plan's waiting AI ideas: add, change or release one record each, which Accept does as
 * the person accepting with every plan check run again, and Dismiss throws away. Several can be
 * accepted at once. */
export function PlanIdeas({ organisationId, state, canDraw, onDecided, alwaysShow = false }: { organisationId: string; state: PlanIdeasState; canDraw: boolean; onDecided?: () => void; alwaysShow?: boolean }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [review, setReview] = useState<{ ideas: PlanIdea[]; report: BatchReport } | null>(null);
  const [dismissing, setDismissing] = useState<PlanIdea[] | null>(null);
  const open = state.planOpen;
  const groups = useMemo(() => groupIdeas(open), [open]);
  // What still uses each release, asked once for all of them. Until it is known, or if it could
  // not be had, a release can be neither accepted nor ticked: no false all-clear.
  const [uses, setUses] = useState<Record<string, DeviceUses>>({});
  const releaseKey = open.filter((i) => i.action === 'release' && !i.stale).map((i) => `${i.id}:${i.version}`).join(',');
  useEffect(() => {
    const ids = open.filter((i) => i.action === 'release' && !i.stale).map((i) => i.id);
    if (ids.length === 0) return;
    let live = true;
    setUses(Object.fromEntries(ids.map((id) => [id, { status: 'loading' } as DeviceUses])));
    fetchIdeaDevices(organisationId, ids).then(
      (found) => live && setUses(Object.fromEntries(ids.map((id) => [id, { status: 'ready', devices: found[id] ?? [] } as DeviceUses]))),
      () => live && setUses(Object.fromEntries(ids.map((id) => [id, { status: 'error' } as DeviceUses]))),
    );
    return () => {
      live = false;
    };
  }, [organisationId, releaseKey]);
  const knownUses = useMemo(() => new Set(Object.entries(uses).filter(([, u]) => u.status === 'ready').map(([id]) => id)), [uses]);
  if (open.length === 0 && done === null && !alwaysShow) return null;

  const several = open.length > 1 && canDraw;
  const pickable = selectableIdeas(open, knownUses);
  const chosen = pickable.filter((i) => picked.has(i.id));

  async function decide(idea: PlanIdea, verb: 'accept' | 'dismiss') {
    setBusy(idea.id);
    setError(null);
    setDone(null);
    try {
      await decidePlanIdea(organisationId, idea, verb);
      setDone(verb === 'accept' ? doneWords(idea) : 'Dismissed. Nothing of it was kept.');
      setPicked((p) => new Set([...p].filter((id) => id !== idea.id)));
      state.reload();
      onDecided?.();
    } catch (e) {
      setError(aiError(e));
    } finally {
      setBusy(null);
    }
  }

  async function preview(ideas: PlanIdea[]) {
    setBusy('batch');
    setError(null);
    setDone(null);
    try {
      const report = await decidePlanIdeas(organisationId, ideas, false);
      setReview({ ideas, report });
    } catch (e) {
      setError(aiError(e));
    } finally {
      setBusy(null);
    }
  }

  async function dismissAll() {
    if (!dismissing) return;
    setBusy('batch');
    setError(null);
    try {
      const report = await decidePlanIdeas(organisationId, dismissing, true, true);
      if (report.applied) {
        setDone(`Dismissed ${plural(dismissing.length, 'idea', 'ideas')}. They weren’t kept.`);
        setDismissing(null);
        setPicked(new Set());
        state.reload();
        onDecided?.();
      } else {
        const why = report.items.find((i) => i.state !== 'ok')?.why;
        setError(`Nothing was dismissed${why ? `: ${why}` : ''}. Reload and pick again.`);
        setDismissing(null);
      }
    } catch (e) {
      setError(aiError(e));
    } finally {
      setBusy(null);
    }
  }

  async function applyAll() {
    if (!review) return;
    setBusy('batch');
    setError(null);
    try {
      const report = await decidePlanIdeas(organisationId, review.ideas, true);
      if (report.applied) {
        setDone(`Applied ${plural(review.ideas.length, 'change', 'changes')} to the IP plan in one go.`);
        setReview(null);
        setPicked(new Set());
        state.reload();
        onDecided?.();
      } else {
        // Something moved between the preview and the confirm: show what the plan says now.
        setReview({ ideas: review.ideas, report });
      }
    } catch (e) {
      setError(aiError(e));
    } finally {
      setBusy(null);
    }
  }

  const heading = (
    <h3 className="ai-plan-ideas__h">
      For the IP plan{' '}
      <Info label="What an IP plan idea is">
        The IP plan is the organisation&apos;s list of prefixes, ranges, addresses, reservations, VLANs and ASNs, kept beside the designs. An AI app with the addresses level can suggest adding a
        record, changing one, or releasing one. Fathom checked it as the plan would when it was sent, so one the plan refuses never gets here. Accepting makes the change as you, checking again
        against the plan as it is now; a change or release is refused when its record has moved on since the AI read it. A reservation you accept is then held by you. Dismiss throws it away. You can
        accept several at once: all of them are applied, or none. These show under every design, since the plan belongs to the whole organisation.
      </Info>
    </h3>
  );

  if (review) {
    return (
      <section className="ai-plan-ideas" data-testid="ai-plan-ideas">
        {heading}
        {error && (
          <p className="ai-error" role="alert">
            {error}
          </p>
        )}
        <BatchReview
          ideas={review.ideas}
          report={review.report}
          busy={busy !== null}
          onBack={() => setReview(null)}
          onApply={() => void applyAll()}
          onDropTrouble={() => {
            const good = new Set(review.report.items.filter((l) => l.state === 'ok').map((l) => l.id));
            const keep = review.ideas.filter((i) => good.has(i.id));
            setPicked(new Set(keep.map((i) => i.id)));
            void preview(keep);
          }}
        />
      </section>
    );
  }

  return (
    <section className="ai-plan-ideas" data-testid="ai-plan-ideas">
      {heading}
      {error && (
        <p className="ai-error" role="alert">
          {error}
        </p>
      )}
      {done && (
        <p className="ai-muted" role="status" data-testid="ai-plan-idea-done">
          {done}
        </p>
      )}
      {open.length === 0 && done === null && <p className="ai-muted">No AI ideas are waiting for the IP plan.</p>}
      {several && (
        <div className="ai-batchbar" data-testid="ai-plan-batchbar">
          <label className="ai-pick">
            <input
              type="checkbox"
              checked={pickable.length > 0 && pickable.every((i) => picked.has(i.id))}
              onChange={(e) => setPicked(e.target.checked ? new Set(pickable.map((i) => i.id)) : new Set())}
            />{' '}
            Select all shown ({pickable.length}
            {open.length > pickable.length ? ` of ${open.length}` : ''})
          </label>
          <button type="button" className="ai-btn btn-main" disabled={chosen.length === 0 || busy !== null} onClick={() => void preview(chosen)} data-testid="ai-plan-review-open">
            Review {chosen.length > 0 ? plural(chosen.length, 'idea', 'ideas') : 'selected'}…
          </button>
          <button type="button" className="ai-btn" disabled={chosen.length === 0 || busy !== null} onClick={() => setDismissing(chosen)} data-testid="ai-plan-dismiss-open">
            Dismiss {chosen.length > 0 ? plural(chosen.length, 'idea', 'ideas') : 'selected'}…
          </button>
        </div>
      )}
      {dismissing && (
        <div className="ai-batchbar ai-batchbar--confirm" role="alertdialog" aria-label="Dismiss ideas" data-testid="ai-plan-dismiss-confirm">
          <span>
            Dismiss {plural(dismissing.length, 'idea', 'ideas')}? {dismissing.length === 1 ? 'It isn’t' : 'They aren’t'} kept, and the AI can send new ones.
          </span>
          <button type="button" className="ai-btn btn-main" disabled={busy !== null} onClick={() => void dismissAll()} data-testid="ai-plan-dismiss-all">
            Dismiss {dismissing.length}
          </button>
          <button type="button" className="ai-btn" onClick={() => setDismissing(null)}>
            Back
          </button>
        </div>
      )}
      {groups.map((g, at) => (
        <div key={g.label || `solo-${at}`} className={g.label ? 'ai-group' : undefined}>
          {g.label && g.ideas.length > 1 && (
            <div className="ai-group__h">
              <span>
                Sent together: {g.label} ({g.ideas.length})
              </span>
              {several && (
                <button type="button" className="org-link" onClick={() => setPicked((p) => new Set([...p, ...g.ideas.filter((i) => !i.stale).map((i) => i.id)]))}>
                  Select these
                </button>
              )}
            </div>
          )}
          {g.ideas.map((idea) => (
            <PlanIdeaCard
              key={idea.id}
              found={uses[idea.id]}
              waitsFor={waitingGroup(idea, open)}
              idea={idea}
              canDraw={canDraw}
              busy={busy !== null}
              picked={several && pickable.includes(idea) ? picked.has(idea.id) : null}
              onPick={(on) => setPicked((p) => (on ? new Set([...p, idea.id]) : new Set([...p].filter((x) => x !== idea.id))))}
              onDecide={(verb) => void decide(idea, verb)}
            />
          ))}
        </div>
      ))}
    </section>
  );
}
