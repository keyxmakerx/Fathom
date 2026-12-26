import { useCallback, useEffect, useRef, useState } from 'react';

import { openElsewhere } from '../../api/estate';
import { fetchWork, type WorkAnswer, type WorkRow } from '../../api/work';
import { clashName, unseenWords } from '../../api/workClashes';
import { ticketHref } from '../../document/work';
import { coverageSentence } from '../inventory/EverywherePanel';
import { OrdersSection } from '../orders/OrdersSection';
import { WarrantiesSection } from '../warranty/WarrantiesSection';
import {
  KIND_FILTERS,
  KIND_WORD,
  busyWords,
  clashWords, frozenWords,
  isLate,
  numberOf,
  sections,
  sitesOf,
  stateLine,
  todayIso,
  whereOf,
  whoOf,
  loadFilters,
  saveFilters,
  WORK_EMPTY,
  WORK_EMPTY_HERE,
  type Filters,
  type KindFilter,
} from './workModel';
import { EmptyState } from '../ui/EmptyState';
import './work.css';

/** How often the list asks again while it is in view: "rows change as the work moves" (r74). */
export const WORK_REFRESH_MS = 5000;

type Loaded = { status: 'loading' } | { status: 'error'; message: string } | { status: 'ready'; answer: WorkAnswer };

function remembered(memory: Map<string, WorkAnswer> | undefined, organisationId: string): Loaded {
  const answer = memory?.get(organisationId);
  return answer ? { status: 'ready', answer } : { status: 'loading' };
}

/**
 * The Work tab (sign-off r74): every maintenance plan, It's down issue and spare on order, away or
 * lent, in every design this person may open, as one list. Each row opens the real thing in its
 * design, so nothing here is a second copy. Rows change as the work moves: the list asks the server
 * again every few seconds while it is in view, and says who is in each design now. On a phone the
 * rows are cards and the filters one menu.
 */
export function WorkPage({
  organisationId,
  currentDesign = null,
  designName = '',
  scoped = false,
  memory,
}: {
  organisationId: string;
  currentDesign?: string | null;
  /** The open design's name, so the site menu names it before it has any work. */
  designName?: string;
  /** UI review r1 (ui-r1-work): Work as the design's fifth view. It starts on this design's work, and keeps its
   * own filters for it; "Every site" in the menu gives the whole list, as on Home. */
  scoped?: boolean;
  /** The last list per organisation, shown at once on coming back while a fresh one is fetched. */
  memory?: Map<string, WorkAnswer>;
}) {
  const [loaded, setLoaded] = useState<Loaded>(() => remembered(memory, organisationId));
  const [done, setDone] = useState<{ open: boolean; answer: WorkAnswer | null; error: string | null }>({ open: false, answer: null, error: null });
  const store = typeof window === 'undefined' ? undefined : window.sessionStorage;
  const filtersDesign = scoped ? currentDesign : null;
  const filtersKey = `${organisationId}/${filtersDesign ?? ''}`;
  const [filters, setFiltersState] = useState<Filters>(() => loadFilters(store, organisationId, filtersDesign));
  const [filtersFor, setFiltersFor] = useState(filtersKey);
  if (filtersFor !== filtersKey) {
    setFiltersFor(filtersKey);
    setFiltersState(loadFilters(store, organisationId, filtersDesign));
  }
  const setFilters = (next: Filters) => {
    setFiltersState(next);
    saveFilters(store, organisationId, next, filtersDesign);
  };
  const busy = useRef(false);
  const [ordersFull, setOrdersFull] = useState(false);

  const load = useCallback(() => {
    if (busy.current) return;
    busy.current = true;
    fetchWork(organisationId)
      .then((answer) => {
        memory?.set(organisationId, answer);
        setLoaded({ status: 'ready', answer });
      })
      .catch((e: unknown) =>
        // A list already shown stays shown when one refresh fails; the next one tries again.
        setLoaded((was) => (was.status === 'ready' ? was : { status: 'error', message: e instanceof Error ? e.message : String(e) })),
      )
      .finally(() => {
        busy.current = false;
      });
  }, [organisationId, memory]);

  useEffect(() => {
    setLoaded(remembered(memory, organisationId));
    setDone({ open: false, answer: null, error: null });
    load();
    const tick = window.setInterval(() => {
      if (document.visibilityState === 'visible') load();
    }, WORK_REFRESH_MS);
    const onShow = () => {
      if (document.visibilityState === 'visible') load();
    };
    document.addEventListener('visibilitychange', onShow);
    return () => {
      window.clearInterval(tick);
      document.removeEventListener('visibilitychange', onShow);
    };
  }, [load, memory, organisationId]);

  const showDone = () => {
    setDone({ open: true, answer: null, error: null });
    fetchWork(organisationId, true)
      .then((answer) => setDone({ open: true, answer, error: null }))
      .catch((e: unknown) => setDone({ open: true, answer: null, error: e instanceof Error ? e.message : String(e) }));
  };

  const orders = <OrdersSection organisationId={organisationId} refreshMs={WORK_REFRESH_MS} onFull={setOrdersFull} />;
  if (ordersFull || loaded.status !== 'ready') {
    return (
      <div className="work" data-testid="work-page">
        {orders}
        {ordersFull ? null : <p className="work__muted">{loaded.status === 'loading' ? 'Gathering the work…' : `Could not gather the work: ${loaded.status === 'error' ? loaded.message : ''}`}</p>}
      </div>
    );
  }
  const { answer } = loaded;
  const { now, coming, counts, clashing } = sections(answer.rows, filters, answer.you);
  const sites = sitesOf(answer.rows, filtersDesign ? { id: filtersDesign, name: designName } : null);
  const hereOnly = filtersDesign != null && filters.design === filtersDesign;
  const hereEmpty = hereOnly && !answer.rows.some((r) => r.design === filtersDesign);
  const today = todayIso();
  const doneRows = done.answer ? sections(done.answer.rows, { ...filters }, done.answer.you) : null;

  return (
    <div className={scoped ? 'work work--in-design' : 'work'} data-testid="work-page">
      {orders}
      <div className="work__bar">
        <div className="work__kinds" role="group" aria-label="Kind of work">
          {KIND_FILTERS.map(([k, label]) => (
            <button
              key={k}
              type="button"
              className={filters.kind === k ? 'work__chip work__chip--on' : 'work__chip'}
              aria-pressed={filters.kind === k}
              onClick={() => setFilters({ ...filters, kind: k })}
            >
              {label} <span className="work__count">{counts[k]}</span>
            </button>
          ))}
        </div>
        {/* On a phone the chips fold into this one menu. */}
        <select className="work__kinds-menu" aria-label="Kind of work" value={filters.kind} onChange={(e) => setFilters({ ...filters, kind: e.currentTarget.value as KindFilter })}>
          {KIND_FILTERS.map(([k, label]) => (
            <option key={k} value={k}>
              {label} ({counts[k]})
            </option>
          ))}
        </select>
        <select aria-label="Site" value={filters.design} onChange={(e) => setFilters({ ...filters, design: e.currentTarget.value })}>
          <option value="">Every site</option>
          {sites.map((s) => (
            <option key={s.id} value={s.id}>
              {s.name}
            </option>
          ))}
        </select>
        <label className="work__mine">
          <input type="checkbox" checked={filters.mine} onChange={(e) => setFilters({ ...filters, mine: e.currentTarget.checked })} /> Mine
        </label>
        {/* Sign-off r105 "also" A: only the work that meets other work, or whose person is on two things then. */}
        <button
          type="button"
          className={filters.clashes ? 'work__chip work__chip--on' : 'work__chip'}
          aria-pressed={filters.clashes}
          onClick={() => setFilters({ ...filters, clashes: !filters.clashes })}
          data-testid="work-clashes-chip"
        >
          Clashes <span className="work__count">{clashing}</span>
        </button>
      </div>

      {answer.rows.length === 0 && !hereOnly ? (
        // No work at any site: say what gathers here and how the first piece starts.
        <EmptyState title="Nothing under way or planned.">{WORK_EMPTY}</EmptyState>
      ) : hereEmpty ? (
        // Inside a design with no work of its own: how the first piece starts, and where the rest is.
        <EmptyState title="Nothing under way or planned in this design.">{WORK_EMPTY_HERE}</EmptyState>
      ) : (
        <>
          <WorkSection title="Now" note="updates live" rows={now} answer={answer} today={today} currentDesign={currentDesign} empty="Nothing under way." />
          <WorkSection title="Coming up and waiting" rows={coming} answer={answer} today={today} currentDesign={currentDesign} empty="Nothing planned or waiting." />
        </>
      )}

      {/* ADR-0110: Home's list only; a design's own Work view is about that design's work. */}
      {scoped ? null : <WarrantiesSection organisationId={organisationId} />}

      {!done.open ? (
        <button type="button" className="btn-quiet" onClick={showDone}>
          Show finished work
        </button>
      ) : done.error ? (
        <p className="work__muted">Could not gather the finished work: {done.error}</p>
      ) : doneRows == null || done.answer == null ? (
        <p className="work__muted">Gathering the finished work…</p>
      ) : (
        <WorkSection title="Finished" rows={[...doneRows.now, ...doneRows.coming]} answer={done.answer} today={today} currentDesign={currentDesign} empty="Nothing finished yet." />
      )}

      <p className="work__muted">{coverageSentence(answer)}</p>
    </div>
  );
}

function WorkSection({
  title,
  note,
  rows,
  answer,
  today,
  currentDesign,
  empty,
}: {
  title: string;
  note?: string;
  rows: readonly WorkRow[];
  answer: WorkAnswer;
  today: string;
  currentDesign: string | null;
  empty: string;
}) {
  return (
    <section className="work__section" aria-label={title}>
      <h3 className="work__label">
        {title}
        {note ? <span className="work__note"> · {note}</span> : null}
      </h3>
      {rows.length === 0 ? (
        <p className="work__muted">{empty}</p>
      ) : (
        <ul className="work__rows">
          <li className="work__head" aria-hidden="true">
            <span>No.</span>
            <span>Kind</span>
            <span>What</span>
            <span>Where</span>
            <span>State</span>
            <span>Who</span>
          </li>
          {rows.map((r) => (
            <WorkItem key={`${r.design}:${r.element}`} row={r} answer={answer} late={isLate(r, today)} currentDesign={currentDesign} />
          ))}
        </ul>
      )}
    </section>
  );
}

/** Under a row's title: what it clashes with, its person's other plans then, and work they can't open (r105). */
function ClashMarks({ row, people }: { row: WorkRow; people: Record<string, string> }) {
  const clash = clashWords(row);
  const busy = busyWords(row, people);
  const frozen = frozenWords(row);
  if (clash === '' && busy === '' && frozen === '' && row.unseen == null) return null;
  return (
    <span className="work__clashes" data-testid="work-clash-marks">
      {row.clashes.length > 0 ? (
        <span className="work__clash" title={row.clashes.map((c) => `${clashName(c)}: ${[c.designName ?? 'Unnamed design', ...c.devices.map((d) => d.name)].join(' · ')}`).join('\n')}>
          {clash}
        </span>
      ) : null}
      {busy !== '' ? <span className="work__clash">{busy}</span> : null}
      {frozen !== '' ? (
        <span className="work__clash" data-testid="work-frozen">
          {frozen}
        </span>
      ) : null}
      {row.unseen ? <span className="work__clash work__clash--unseen">{unseenWords(row.unseen)}</span> : null}
    </span>
  );
}

function WorkItem({ row, answer, late, currentDesign }: { row: WorkRow; answer: WorkAnswer; late: boolean; currentDesign: string | null }) {
  const who = whoOf(row, answer);
  const href = ticketHref(row.ticket);
  return (
    <li className={late ? 'work__row work__row--late' : 'work__row'} data-testid="work-row">
      <span className="work__number">{numberOf(row)}</span>
      <span className="work__kind">{KIND_WORD[row.kind]}</span>
      <span className="work__what">
        <button type="button" className="btn-link" onClick={() => openElsewhere(row.design, row.open)}>
          {row.title}
        </button>
        {row.ticket ? (
          <span className="work__ticket">
            {href ? (
              <a href={href} target="_blank" rel="noopener noreferrer">
                {row.ticket.length > 40 ? 'Outside ticket' : row.ticket}
              </a>
            ) : (
              row.ticket
            )}
          </span>
        ) : null}
        {row.comments > 0 ? <span className="work__comments">{row.comments === 1 ? '1 comment' : `${row.comments} comments`}</span> : null}
        <ClashMarks row={row} people={answer.people} />
      </span>
      <span className="work__where">{whereOf(row, currentDesign)}</span>
      <span className="work__state">
        {stateLine(row)}
        {late ? <span className="work__late"> · late</span> : null}
      </span>
      <span className="work__who">
        {who.assigned ? (
          <span className="work__av" title={who.assigned.name}>
            {who.assigned.initials}
          </span>
        ) : who.gone ? (
          <span className="work__muted">someone no longer here</span>
        ) : (
          <span className="work__muted">nobody yet</span>
        )}
        {who.inIt.length > 0 ? (
          <span className="work__in" title={who.inIt.map((p) => p.name).join(', ')}>
            in it now: {who.inIt.map((p) => p.initials).join(' ')}
          </span>
        ) : null}
      </span>
    </li>
  );
}
