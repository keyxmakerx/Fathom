import { memo, useCallback, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type Ref } from 'react';

import type { Document } from '../../document/model';
import { listPlans } from '../../document/plans';
import { batchActor } from '../../document/undo';
import { whoNamer } from '../collab/changesSince';
import { OUTCOME_WORD, windowText } from '../plans/plansModel';
import { nextFocus } from './jumpTree';
import { recordLines, rowWhen, rowWhenParts, trailRows, TRAIL_PAGE, whoLabel, type RecordLine, type TrailRow } from './trail';
import {
  filterBatches,
  filterChoices,
  isFiltered,
  KIND_WORDS,
  NO_FILTER,
  planGroups,
  trailShow,
  WHEN_WORDS,
  type TrailFilter,
  type TrailKind,
  type TrailShow,
  type TrailWhen,
} from './trailFilter';
import './racks.css';
import { EmptyState } from '../ui/EmptyState';

export interface TrailProps {
  doc: Document;
  /** The signed-in account's own ulid, or `null` in the moment between an
   * expired session and the shell noticing (`useDesignSession.ts`'s own
   * comment on the same gap). */
  accountId: string | null;
  /** The signed-in account's own address, shown when a row of theirs is pointed at. */
  accountAddress: string | null;
  /** The design the names heard are kept for (`whoNamer`). */
  designId: string | undefined;
  /** `DesignPlace.tsx`'s own approximation of ADR-0053 §4's "present in the
   * last version opened or saved" — see that file's header for what this
   * client can and cannot actually observe about a save's own completion. */
  sealedBatchIds: ReadonlySet<string>;
  /** ADR-0053 §3: "a colleague's batch in between... is a refusal wash
   * naming that change, never a silent overwrite." `null` when the last
   * undo/redo was not refused. */
  undoRefusal: string | null;
  /** ADR-0053 §4: "a comment on a pending change is a batch field" — held a
   * beat above this component (`RacksPlace.tsx`) so it survives whichever
   * change it ends up sealed into. */
  pendingComment: string;
  onPendingCommentChange: (text: string) => void;
  /** Sign-off d49: this reader may put back a colleague's change (a Steward of the design's folder). */
  mayPutBack?: boolean;
  onPutBack?: (batchId: string) => void;
  /** Sign-off d49: a folder's rule hides the trail from people who can only view. */
  hidden?: boolean;
  /** Sign-off d49: draw the filtered changes on the canvas as tracked changes; null puts the drawing back. */
  onShowOnCanvas?: (show: TrailShow | null) => void;
}

/** The record a press on a row opens: each line a name and its value. Not part of the button, so it can be selected and copied. */
export function TrailRecord({ id, lines, listRef }: { id: string; lines: readonly RecordLine[]; listRef?: Ref<HTMLDListElement> }) {
  return (
    <dl className="racks-trail__record" id={id} ref={listRef}>
      {lines.map((line) => (
        <div key={line.label} className="racks-trail__record-line">
          <dt>{line.label}</dt>
          <dd>{line.value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** A drag over a row's words selects them, as it did before a row could be pressed, and is not a press.
 * `clicks` is the event's own count: 0 for Enter and Space, which always press. */
function selectedIn(row: HTMLElement, clicks: number): boolean {
  if (clicks === 0) return false;
  const sel = window.getSelection();
  return sel != null && !sel.isCollapsed && (row.contains(sel.anchorNode) || row.contains(sel.focusNode));
}

/** The time of a row; the day goes under it when it is not today's. */
function WhenCell({ ms }: { ms: number }) {
  const { day, clock } = rowWhenParts(ms);
  return day === null ? <>{clock}</> : <>{clock}<span className="racks-trail__day">{day}</span></>;
}

/** The person reading: their own rows carry their address. */
interface Reader {
  accountId: string | null;
  address: string | null;
}

/** What a pointer reads by resting on a name: the whole account id behind it. A press on the row shows the same. */
function accountTitle(row: TrailRow, reader: Reader): string | undefined {
  if (row.account === null) return undefined;
  if (row.account === reader.accountId && reader.address != null) return `${reader.address} · account ${row.account}`;
  return row.who === 'a colleague' ? `Account ${row.account}` : `${row.who} · account ${row.account}`;
}

interface TrailItemProps {
  row: TrailRow;
  reader: Reader;
  open: boolean;
  /** This is the row Tab stops at. */
  stop: boolean;
  pulsing: boolean;
  recordId: string;
  recordRef: Ref<HTMLDListElement>;
  onToggle: (batchId: string) => void;
  onFocusRow: (batchId: string) => void;
  /** Offered under an open record of a colleague's change, to a Steward. */
  onPutBack?: (batchId: string) => void;
}

/** Sign-off d49: under a colleague's change, a Steward can put it back, as a new change naming whose it reverses. Asked once. */
function PutBack({ row, onPutBack }: { row: TrailRow; onPutBack: (batchId: string) => void }) {
  const [asking, setAsking] = useState(false);
  const whose = row.who === 'a colleague' ? 'This colleague’s change' : `${row.who}’s change`;
  return (
    <div className="racks-trail__putback" data-testid="trail-put-back">
      <div className="racks-trail__putback-head">{whose}</div>
      {asking ? (
        <>
          <p className="racks-trail__putback-note">
            Put back “{row.what}”? Fathom adds a new change that reverses it and names whose it was. If anything done since depends on it, Fathom
            refuses and says which change.
          </p>
          <span className="racks-trail__putback-actions">
            <button type="button" className="btn-main btn-small" onClick={() => onPutBack(row.batchId)} data-testid="trail-put-back-confirm">
              Put it back
            </button>
            <button type="button" className="btn-quiet btn-small" onClick={() => setAsking(false)}>
              Keep it
            </button>
          </span>
        </>
      ) : (
        <>
          <button type="button" className="btn-small" onClick={() => setAsking(true)} data-testid="trail-put-back-open">
            Put this back…
          </button>
          <span className="racks-trail__putback-note"> Stewards only. Adds a new change naming whose it reverses.</span>
        </>
      )}
    </div>
  );
}

/** One change: its row, and under it the record a press opens. Remembered, so that a press or an arrow key
 * draws again the one or two rows it changes and not the whole trail. */
const TrailItem = memo(function TrailItem({ row, reader, open, stop, pulsing, recordId, recordRef, onToggle, onFocusRow, onPutBack }: TrailItemProps) {
  return (
    <li className="racks-trail__item">
      <button
        type="button"
        className={pulsing ? 'racks-trail__row racks-trail__row--new' : 'racks-trail__row'}
        aria-expanded={open}
        aria-controls={open ? recordId : undefined}
        tabIndex={stop ? 0 : -1}
        onFocus={() => onFocusRow(row.batchId)}
        onClick={(e) => {
          if (!selectedIn(e.currentTarget, e.detail)) onToggle(row.batchId);
        }}
      >
        <span className="racks-trail__cell racks-trail__col--when">
          <WhenCell ms={row.whenMs} />
        </span>
        <span className="racks-trail__cell racks-trail__col--who" title={accountTitle(row, reader)}>
          {row.who}
        </span>
        <span className="racks-trail__cell racks-trail__col--what">
          <span title={`Recorded as: ${row.label}`}>
            {row.what}
            {row.on != null ? <> · <span className="racks-trail__on">{row.on}</span></> : null}
          </span>
          {row.why != null && row.why !== '' ? <span className="racks-trail__why">{row.why}</span> : null}
        </span>
        <span className="racks-trail__cell racks-trail__col--seal">{row.sealed ? 'sealed' : 'pending'}</span>
      </button>
      {open ? <TrailRecord id={recordId} lines={recordLines(row, reader)} listRef={recordRef} /> : null}
      {open && onPutBack && row.account !== null && row.account !== reader.accountId ? <PutBack row={row} onPutBack={onPutBack} /> : null}
    </li>
  );
});

/** The rows, which one is open, and which one Tab stops at. Apart from `Trail`, so that moving between rows
 * does not read the whole trail off the document again.
 *
 * A row is a button: a press opens the record behind it (`recordLines`), one at a time. The rows are one stop
 * for Tab, and the arrow keys, Home and End move between them, so a long trail is not a long walk to the
 * comment box under it. */
function TrailList({
  rows,
  pulsingId,
  accountId,
  accountAddress,
  onPutBack,
  label = 'Changes, newest first',
}: {
  rows: readonly TrailRow[];
  pulsingId: string | null;
  accountId: string | null;
  accountAddress: string | null;
  onPutBack?: (batchId: string) => void;
  label?: string;
}) {
  const reader = useMemo<Reader>(() => ({ accountId, address: accountAddress }), [accountId, accountAddress]);

  const [openId, setOpenId] = useState<string | null>(null);
  const toggle = useCallback((batchId: string) => setOpenId((was) => (was === batchId ? null : batchId)), []);
  const recordId = useId();
  const recordRef = useRef<HTMLDListElement>(null);
  // A record opened on the last row in sight is brought into sight.
  useEffect(() => {
    if (openId != null) recordRef.current?.scrollIntoView?.({ block: 'nearest' });
  }, [openId]);

  // The one row Tab stops at: the row last focused, or the newest.
  const [stopId, setStopId] = useState<string | null>(null);
  const stop = rows.some((row) => row.batchId === stopId) ? stopId : (rows[0]?.batchId ?? null);
  const onRowsKey = (e: KeyboardEvent<HTMLOListElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const items = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>('.racks-trail__row'));
    const to = nextFocus(items.length, items.indexOf(document.activeElement as HTMLButtonElement), e.key);
    if (to == null) return;
    // The drawing listens for the arrow keys too, to move what is selected. This press is for the trail.
    e.preventDefault();
    e.stopPropagation();
    items[to]?.focus();
  };

  return (
    <ol className="racks-trail__list" aria-label={label} onKeyDown={onRowsKey}>
      {rows.map((row) => (
        <TrailItem
          key={row.batchId}
          row={row}
          reader={reader}
          open={row.batchId === openId}
          stop={row.batchId === stop}
          pulsing={row.batchId === pulsingId}
          recordId={recordId}
          recordRef={recordRef}
          onToggle={toggle}
          onFocusRow={setStopId}
          onPutBack={onPutBack}
        />
      ))}
    </ol>
  );
}

/**
 * The trail beside the drawing (ADR-0053 §4, `design/proposals/screens/Undo.dc.html`):
 * the document's batches, newest first, who and when, sealed or pending, and
 * a one-line comment box for whatever the next change turns out to be.
 * Every row is read straight off `trailRows` (`trail.ts`) — this component
 * only draws it and owns the new-row pulse, UI-SPEC "Motion" #4: "State
 * change pulses once and settles. Never blinks, never loops."
 */
export function Trail({
  doc,
  accountId,
  accountAddress,
  designId,
  sealedBatchIds,
  undoRefusal,
  pendingComment,
  onPendingCommentChange,
  mayPutBack = false,
  onPutBack,
  hidden = false,
  onShowOnCanvas,
}: TrailProps) {
  // A page at a time: the newest rows first, and the older ones when asked for.
  const [shown, setShown] = useState(TRAIL_PAGE);
  const [filter, setFilter] = useState<TrailFilter>(NO_FILTER);
  const [showing, setShowing] = useState(false);
  const filtered = isFiltered(filter);
  const total = doc.batches.length;
  const kept = useMemo(() => (filtered ? filterBatches(doc, filter) : null), [doc, filter, filtered]);
  const nameOf = useMemo(() => whoNamer(accountId, designId), [accountId, designId]);
  const rows = useMemo(() => trailRows(doc, nameOf, sealedBatchIds, shown, kept ?? undefined), [doc, nameOf, sealedBatchIds, shown, kept]);
  const count = kept === null ? total : kept.length;
  const plan = useMemo(() => (filter.plan === null ? null : (listPlans(doc).find((p) => p.id === filter.plan) ?? null)), [doc, filter.plan]);

  // Show on canvas follows the filter while it is on, and stops when the filter is cleared or the trail closes.
  useEffect(() => {
    if (!onShowOnCanvas) return;
    if (!showing || kept === null) {
      onShowOnCanvas(null);
      return;
    }
    onShowOnCanvas(trailShow(doc, kept, (b) => whoLabel(batchActor(doc, b), nameOf), rowWhen));
  }, [showing, kept, doc, nameOf, onShowOnCanvas]);
  useEffect(() => () => onShowOnCanvas?.(null), [onShowOnCanvas]);
  useEffect(() => {
    if (!filtered) setShowing(false);
  }, [filtered]);

  // Motion #4: "a new entry pulses once and settles" — never on the very
  // first render (there is nothing "new" about a trail that just loaded),
  // only when the top row's own id changes from whatever it was a moment
  // ago.
  const topIdRef = useRef<string | null | undefined>(undefined);
  const [pulsingId, setPulsingId] = useState<string | null>(null);
  useEffect(() => {
    const topId = rows[0]?.batchId ?? null;
    const prev = topIdRef.current;
    topIdRef.current = topId;
    if (prev === undefined || topId === prev || topId === null) return undefined;
    setPulsingId(topId);
    const timer = setTimeout(() => setPulsingId(null), 260);
    return () => clearTimeout(timer);
  }, [rows]);

  if (hidden) {
    return (
      <div className="racks-trail" aria-label="Trail">
        <EmptyState className="racks-trail__empty" title="The trail is kept to people who can draw here.">
          A Steward set this folder so that only people with Draw or Steward read its designs’ trail. The design itself is the same for you.
        </EmptyState>
      </div>
    );
  }

  const putBack = mayPutBack ? onPutBack : undefined;

  return (
    <div className="racks-trail" aria-label="Trail">
      <div className="racks-trail__head">
        <span className="racks-trail__sub">changes are only ever added, never rewritten · press a row for its full record</span>
      </div>

      <TrailFilters doc={doc} filter={filter} nameOf={nameOf} onChange={(f) => setFilter(f)} />
      {filtered ? (
        <div className="racks-trail__count" data-testid="trail-count">
          {count} of {total} {total === 1 ? 'change' : 'changes'}
          {onShowOnCanvas && count > 0 ? (
            <>
              {' · '}
              <button type="button" className="racks-trail__show" aria-pressed={showing} onClick={() => setShowing((v) => !v)} data-testid="trail-show-on-canvas">
                {showing ? 'Showing on canvas' : 'Show on canvas'}
              </button>
            </>
          ) : null}
        </div>
      ) : null}

      {plan !== null && kept !== null ? (
        <PlanView plan={plan} batches={kept} doc={doc} nameOf={nameOf} sealedBatchIds={sealedBatchIds} accountId={accountId} accountAddress={accountAddress} onPutBack={putBack} />
      ) : (
        <>
          <div className="racks-trail__cols" aria-hidden="true">
            <span className="racks-trail__col racks-trail__col--when">When</span>
            <span className="racks-trail__col racks-trail__col--who">Who</span>
            <span className="racks-trail__col racks-trail__col--what">What changed</span>
            <span className="racks-trail__col racks-trail__col--seal">Seal</span>
          </div>

          <div className="racks-trail__rows">
            {rows.length === 0 ? (
              filtered ? (
                <EmptyState className="racks-trail__empty" title="No change matches.">Clear a filter to see more of the trail.</EmptyState>
              ) : (
                <EmptyState className="racks-trail__empty" title="No changes yet.">Every edit to this design is recorded here, with who made it and when.</EmptyState>
              )
            ) : (
              <TrailList rows={rows} pulsingId={pulsingId} accountId={accountId} accountAddress={accountAddress} onPutBack={putBack} />
            )}
            {count > rows.length ? (
              <button type="button" className="racks-trail__more" onClick={() => setShown((n) => n + TRAIL_PAGE)}>
                Show {Math.min(TRAIL_PAGE, count - rows.length)} older changes ({count - rows.length} not shown)
              </button>
            ) : null}
          </div>
        </>
      )}

      {undoRefusal != null ? <div className="racks-trail__refusal">{undoRefusal}</div> : null}

      <div className="racks-trail__comment">
        <label className="racks-trail__comment-label" htmlFor="racks-trail-comment">
          Why? (optional — sealed into the next change)
        </label>
        <input
          id="racks-trail-comment"
          className="racks-trail__comment-input"
          value={pendingComment}
          onChange={(e) => onPendingCommentChange(e.target.value)}
          placeholder="a line for the next change"
        />
      </div>
    </div>
  );
}

/** Sign-off d49: the filter chips. A filter in use is a chip that names it and clears with a press; one not in use is a
 * small menu named for what it filters. */
function TrailFilters({ doc, filter, nameOf, onChange }: { doc: Document; filter: TrailFilter; nameOf: (account: string) => string; onChange: (f: TrailFilter) => void }) {
  const choices = useMemo(() => filterChoices(doc), [doc]);
  const set = (patch: Partial<TrailFilter>) => onChange({ ...filter, ...patch });
  const who = (value: string) => (value === 'local' ? 'local' : nameOf(value));
  const chip = (label: string, value: string, clear: Partial<TrailFilter>, testid: string) => (
    <button key={testid} type="button" className="racks-trail__chip racks-trail__chip--on" onClick={() => set(clear)} aria-label={`${label}: ${value}. Clear`} data-testid={testid}>
      {label}: {value} <span aria-hidden="true">×</span>
    </button>
  );
  const menu = (label: string, options: { value: string; words: string }[], pick: (v: string) => void, testid: string) => (
    <select key={testid} className="racks-trail__chip" aria-label={`Filter by ${label.toLowerCase()}`} value="" onChange={(e) => e.target.value !== '' && pick(e.target.value)} data-testid={testid}>
      <option value="">{label} ▾</option>
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.words}
        </option>
      ))}
    </select>
  );
  const planTitle = choices.plans.find((p) => p.value === filter.plan)?.title ?? 'a plan';
  const onName = choices.on.find((o) => o.value === filter.on)?.name ?? 'a thing';
  return (
    <div className="racks-trail__filters" role="group" aria-label="Filter the trail">
      {filter.who !== null
        ? chip('Who', who(filter.who), { who: null }, 'trail-filter-who')
        : menu('Who', choices.who.map((w) => ({ value: w.value, words: who(w.value) })), (v) => set({ who: v }), 'trail-filter-who')}
      {filter.when !== null
        ? chip('When', WHEN_WORDS[filter.when].toLowerCase(), { when: null }, 'trail-filter-when')
        : menu('When', (Object.keys(WHEN_WORDS) as TrailWhen[]).map((w) => ({ value: w, words: WHEN_WORDS[w] })), (v) => set({ when: v as TrailWhen }), 'trail-filter-when')}
      {filter.what !== null
        ? chip('What', KIND_WORDS[filter.what].toLowerCase(), { what: null }, 'trail-filter-what')
        : menu('What', (Object.keys(KIND_WORDS) as TrailKind[]).map((k) => ({ value: k, words: KIND_WORDS[k] })), (v) => set({ what: v as TrailKind }), 'trail-filter-what')}
      {filter.on !== null
        ? chip('On', onName, { on: null }, 'trail-filter-on')
        : choices.on.length > 0
          ? menu('On', choices.on.map((o) => ({ value: o.value, words: o.name })), (v) => set({ on: v }), 'trail-filter-on')
          : null}
      {filter.plan !== null
        ? chip('Plan', planTitle, { plan: null }, 'trail-filter-plan')
        : choices.plans.length > 0
          ? menu('Plan', choices.plans.map((p) => ({ value: p.value, words: p.title })), (v) => set({ plan: v }), 'trail-filter-plan')
          : null}
    </div>
  );
}

/** Sign-off d49: the maintenance view. A plan's changes, each under the step that was live when it was made, then those
 * made in its window when no step was; the outcome as the person wrote it, never inferred. */
function PlanView({
  plan,
  batches,
  doc,
  nameOf,
  sealedBatchIds,
  accountId,
  accountAddress,
  onPutBack,
}: {
  plan: NonNullable<ReturnType<typeof listPlans>[number]>;
  batches: readonly Document['batches'][number][];
  doc: Document;
  nameOf: (account: string) => string;
  sealedBatchIds: ReadonlySet<string>;
  accountId: string | null;
  accountAddress: string | null;
  onPutBack?: (batchId: string) => void;
}) {
  const groups = planGroups(plan, batches);
  const outcome = plan.outcome ? OUTCOME_WORD[plan.outcome] : plan.stage === 'recorded' ? 'Recorded, no outcome written' : 'Not recorded yet';
  return (
    <div className="racks-trail__plan" data-testid="trail-plan-view">
      <div className="racks-trail__plan-head">
        <span className="racks-trail__plan-window">
          Window {windowText(plan.windowStart, plan.windowEnd) || 'not set'}. Changes made in the window, under the step that was live.
        </span>
        <span className="racks-trail__outcome" data-testid="trail-plan-outcome">
          Outcome · {outcome}
        </span>
      </div>
      {groups.map((g) => {
        const rows = trailRows(doc, nameOf, sealedBatchIds, Infinity, g.batches);
        return (
          <section key={g.step ?? 'outside'} className="racks-trail__plan-group">
            <div className="racks-trail__plan-step">
              {g.step === null ? <span className="racks-trail__plan-outside">Outside any step</span> : <><strong>{g.step}</strong> · {g.change || 'A step'}</>}
            </div>
            {rows.length === 0 ? (
              <p className="racks-trail__plan-none">No change was made while this step was live.</p>
            ) : (
              <TrailList rows={rows} pulsingId={null} accountId={accountId} accountAddress={accountAddress} onPutBack={onPutBack} label={g.step === null ? 'Outside any step' : `Step ${g.step}`} />
            )}
          </section>
        );
      })}
    </div>
  );
}
