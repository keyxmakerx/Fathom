// The Every site stop as the overview (ADR-0095 decisions 7 to 11, card d44): the board `overview.ts` lays out.
// Sites are moved by dragging. A steward of the site's folder keeps the spot (it is the folder's); anyone else's
// move lasts until they leave the overview. A press without a drag opens the site, as the box always did.

import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from 'react';

import { fetchConnections, type ConnectionsAnswer } from '../../api/estate';
import { setScopeOverview, type Scope } from '../../api/scopes';
import { placeRoleLabel } from '../organisation/place';
import { ConnectionPoints } from './ConnectionPoints';
import { Diamond } from './Diamond';
import { DIAMOND, bundleWords, overview, type OverviewFilter, type Pt } from './overview';
import { PlaceBox } from './PlacesMap';
import type { MapBox } from './placesMap';

export interface OverviewData {
  organisationId: string;
  /** Every design the person may read, and its folder. */
  designs: readonly { designId: string; scopeId: string }[];
  /** A folder the server changed (a steward kept a spot). */
  onScopeChanged: (scope: Scope) => void;
}

export interface EstateOverviewProps {
  /** Every site the person may read, unfolded (`mapView`'s boxes and stacks together). */
  boxes: readonly MapBox[];
  scopes: readonly Scope[];
  data: OverviewData;
  onOpen: (box: MapBox) => void;
}

/** The board's margin round what it draws. */
const PAD = 48;
/** A press that moves less than this is a click. */
const DRAG_PX = 4;
/** Spots land on this grid, as boxes do on the canvas. */
const SNAP = 4;

const FILTERS: { id: OverviewFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'ours', label: 'Our sites' },
  { id: 'customers', label: 'Customers' },
];

export function EstateOverview({ boxes, scopes, data, onOpen }: EstateOverviewProps) {
  const [filter, setFilter] = useState<OverviewFilter>('all');
  const [answer, setAnswer] = useState<ConnectionsAnswer | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [listOpen, setListOpen] = useState(false);
  const [session, setSession] = useState<ReadonlyMap<string, Pt>>(new Map());
  const [drag, setDrag] = useState<{ id: string; x: number; y: number } | null>(null);
  const [unfolded, setUnfolded] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const press = useRef<{ box: MapBox; sx: number; sy: number; ox: number; oy: number; moved: boolean } | null>(null);
  // The click that ends a drag does not open the site.
  const dragged = useRef(false);

  useEffect(() => {
    let gone = false;
    fetchConnections(data.organisationId).then(
      (a) => !gone && setAnswer(a),
      (e: unknown) => !gone && setFailed(e instanceof Error ? e.message : 'the index did not answer'),
    );
    return () => {
      gone = true;
    };
  }, [data.organisationId]);

  const live = useMemo(() => (drag == null ? session : new Map([...session, [drag.id, { x: drag.x, y: drag.y }]])), [session, drag]);
  const view = useMemo(() => overview({ boxes, scopes, designs: data.designs, points: answer?.points ?? [], session: live, filter }), [boxes, scopes, data.designs, answer, live, filter]);

  if (listOpen && answer != null) return <ConnectionPoints points={answer.points} designs={answer.designs} more={answer.more} onBack={() => setListOpen(false)} />;

  const all = [...view.sites, ...view.stacks];
  const minX = Math.min(0, ...all.map((r) => r.x)) - PAD;
  const minY = Math.min(0, ...all.map((r) => r.y), ...view.bundles.flatMap((b) => b.path.map((p) => p.y - 30))) - PAD;
  const width = Math.max(...all.map((r) => r.x + r.w), 0) + PAD - minX;
  const height = Math.max(...all.map((r) => r.y + r.h), 0) + PAD - minY;
  const unfoldedStack = view.stacks.find((s) => (s.hubId ?? `role:${s.role}`) === unfolded) ?? null;

  const onDown = (box: MapBox, x: number, y: number) => (e: ReactPointerEvent) => {
    if (e.button !== 0) return;
    // No capture here: a press that never moves must stay a click on the box's own button.
    press.current = { box, sx: e.clientX, sy: e.clientY, ox: x, oy: y, moved: false };
  };
  const onMove = (e: ReactPointerEvent) => {
    const p = press.current;
    if (p == null) return;
    const [dx, dy] = [e.clientX - p.sx, e.clientY - p.sy];
    if (!p.moved && Math.hypot(dx, dy) < DRAG_PX) return;
    if (!p.moved) (e.currentTarget as HTMLElement).setPointerCapture?.(e.pointerId);
    p.moved = true;
    setDrag({ id: p.box.scope.scopeId, x: p.ox + dx, y: p.oy + dy });
  };
  const onUp = (e: ReactPointerEvent) => {
    const p = press.current;
    press.current = null;
    if (p == null || !p.moved) return;
    const { box } = p;
    dragged.current = true;
    const at: [number, number] = [Math.round((p.ox + e.clientX - p.sx) / SNAP) * SNAP, Math.round((p.oy + e.clientY - p.sy) / SNAP) * SNAP];
    setDrag(null);
    setSession((cur) => new Map([...cur, [box.scope.scopeId, { x: at[0], y: at[1] }]]));
    if (box.scope.capability !== 'steward') {
      setNote(`${box.scope.displayName} moved for now. Only a steward of the folder can keep where it sits.`);
      return;
    }
    setScopeOverview(data.organisationId, box.scope.scopeId, { at }).then(
      (scope) => {
        data.onScopeChanged(scope);
        setSession((cur) => {
          const next = new Map(cur);
          next.delete(scope.scopeId);
          return next;
        });
        setNote(null);
      },
      (err: unknown) => setNote(`${box.scope.displayName} could not be kept there: ${err instanceof Error ? err.message : 'refused'}. It stays there for now.`),
    );
  };

  return (
    <div className="estate-overview" data-testid="estate-overview">
      <div className="estate-overview__bar">
        <div className="shell-bar__lenses" role="group" aria-label="Show">
          {FILTERS.map((f) => (
            <button key={f.id} type="button" aria-pressed={filter === f.id} className={filter === f.id ? 'shell-lens shell-lens--on' : 'shell-lens'} onClick={() => setFilter(f.id)} data-testid={`overview-filter-${f.id}`}>
              {f.label}
            </button>
          ))}
        </div>
        <span className="estate-overview__gap" />
        <button type="button" className="btn btn-small" disabled={answer == null} onClick={() => setListOpen(true)} data-testid="connection-points-button">
          Connection points{answer != null ? ` ${answer.points.length}${answer.more ? '+' : ''}` : ''}
        </button>
      </div>
      {failed != null && <p className="estate-overview__note">Links between sites could not be read: {failed}.</p>}
      {answer != null && answer.behind > 0 && <p className="estate-overview__note">{answer.behind} {answer.behind === 1 ? 'design is' : 'designs are'} still being read; their links will follow.</p>}
      {note != null && (
        <p className="estate-overview__note" role="status">
          {note}
        </p>
      )}
      <div className="estate-overview__scroll">
        <div className="estate-overview__board" style={{ width, height }} onPointerMove={onMove} onPointerUp={onUp} onPointerCancel={() => ((press.current = null), setDrag(null))}>
          <svg className="estate-overview__ink" width={width} height={height} viewBox={`${minX} ${minY} ${width} ${height}`} aria-hidden="true">
            {view.bundles.map((b) => {
              const [top, bottom] = bundleWords(b);
              const lx = b.upright ? b.label.x + 10 : b.label.x;
              const ly = b.upright ? b.label.y + 4 : b.label.y - 6;
              return (
                <g key={b.key} data-testid="overview-bundle" data-a={b.a} data-b={b.b} data-from={`${b.from.x},${b.from.y}`} data-to={`${b.to.x},${b.to.y}`}>
                  <polyline points={b.path.map((p) => `${p.x},${p.y}`).join(' ')} fill="none" stroke="var(--ink)" strokeWidth={Math.min(1.4 + b.count * 0.4, 4)} strokeLinejoin="miter" />
                  <text x={lx} y={ly} textAnchor={b.upright ? 'start' : 'middle'} className="estate-overview__words" data-testid="overview-bundle-words">
                    <tspan x={lx} dy={bottom === '' || b.upright ? 0 : -12}>
                      {top}
                    </tspan>
                    {bottom !== '' && (
                      <tspan x={lx} dy={13}>
                        {bottom}
                      </tspan>
                    )}
                  </text>
                  {[b.from, b.to].map((p, i) => (
                    <path key={i} d={`M${p.x} ${p.y - DIAMOND}L${p.x + DIAMOND} ${p.y}L${p.x} ${p.y + DIAMOND}L${p.x - DIAMOND} ${p.y}Z`} fill="var(--page)" stroke="var(--ink)" strokeWidth={1.4} data-testid="overview-diamond" />
                  ))}
                </g>
              );
            })}
            {view.stackLines.map((l) => (
              <g key={l.key} data-testid="overview-stack-line">
                <line x1={l.from.x} y1={l.from.y} x2={l.to.x} y2={l.to.y} stroke="var(--ink)" strokeWidth={2} />
                <text x={(l.from.x + l.to.x) / 2 + 8} y={(l.from.y + l.to.y) / 2} className="estate-overview__words">
                  ×{l.count}
                </text>
                <path d={`M${l.to.x} ${l.to.y - DIAMOND}L${l.to.x + DIAMOND} ${l.to.y}L${l.to.x} ${l.to.y + DIAMOND}L${l.to.x - DIAMOND} ${l.to.y}Z`} fill="var(--page)" stroke="var(--ink)" strokeWidth={1.4} data-testid="overview-diamond" />
              </g>
            ))}
          </svg>
          {view.sites.map((s) => (
            <div
              key={s.box.scope.scopeId}
              className={`estate-overview__spot${drag?.id === s.box.scope.scopeId ? ' is-dragging' : ''}`}
              style={{ left: s.x - minX, top: s.y - minY, width: s.w, height: s.h }}
              data-testid="overview-site"
              data-site={s.box.scope.scopeId}
              data-placed={s.placed}
              onPointerDown={onDown(s.box, s.x, s.y)}
            >
              <PlaceBox
                box={s.box}
                opens
                onOpen={() => {
                  if (dragged.current) dragged.current = false;
                  else onOpen(s.box);
                }}
              />
            </div>
          ))}
          {view.stacks.map((st) => {
            const id = st.hubId ?? `role:${st.role}`;
            return (
              <div key={id} className="estate-overview__spot" style={{ left: st.x - minX, top: st.y - minY, width: st.w, height: st.h }}>
                <button type="button" className="places-map__stack" data-testid="places-stack" onClick={() => setUnfolded(unfolded === id ? null : id)} aria-expanded={unfolded === id} title="Show each one">
                  <span className="places-map__stack-count">{st.boxes.length}</span>
                  <span>{st.hubId != null ? `On ${st.hubName} · ${st.boxes.length === 1 ? 'customer network' : 'customer networks'}` : `${placeRoleLabel(st.role)} sites`}</span>
                </button>
              </div>
            );
          })}
        </div>
      </div>
      {unfoldedStack != null && (
        <ul className="places-map__boxes estate-overview__unfolded" aria-label="Sites in the stack" data-testid="overview-unfolded">
          {unfoldedStack.boxes.map((b) => (
            <li key={b.scope.scopeId}>
              <PlaceBox box={b} opens onOpen={() => onOpen(b)} />
            </li>
          ))}
        </ul>
      )}
      <p className="estate-overview__key">
        <Diamond size={11} /> a connection point, where one network meets another. Bundles count the links between two sites and carry their carrier and circuit. Sites are placed by hand.
      </p>
    </div>
  );
}
