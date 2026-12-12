// ADR-0102, the bench: jot mode for several things at once. Racks, shelves, walls and boxes pulled out
// together at the faceplate zoom, arranged by hand, cabled between. Where things sit is scratch and never
// written; a cable drawn here is recorded exactly as one drawn on the rack. Back or Esc puts everything back.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type JSX, type PointerEvent as ReactPointerEvent } from 'react';

import type { ClosetView } from '../../document/view';
import type { Selection } from '../drawing/contract';
import { SHEATH_VAR } from '../drawing/sheath';
import { Plate } from '../jot/JotPlate';
import { cablePath, NAME_PX, type JotPlate } from '../jot/jotLayout';
import { useLead, type Pt } from '../jot/useLead';
import { plainKeyIsElsewhere } from '../shell/keyOwner';
import { benchSummary, bringInRows, pullOut, pushBack } from './benchItems';
import { benchCables, benchLayout, benchPlates, itemKey, plateOfPort, portAt, RACK_TITLE_PX, U_COL, type BenchBlock, type BenchItem, type BenchPlate, type BenchRack, type Side } from './benchLayout';
import '../jot/jot.css';
import './bench.css';

export interface BenchViewProps {
  view: ClosetView;
  items: readonly BenchItem[];
  onItemsChange: (items: BenchItem[]) => void;
  canDraw: boolean;
  selected: Selection | null;
  onSelect: (selection: Selection | null) => void;
  /** Puts everything back where it lives and leaves the bench. */
  onBack: () => void;
  /** Records a cable; `false` when it was refused, and the lead springs back. */
  onConnect: (fromPortId: string, toPortId: string) => boolean | void;
  onDisconnect: (cableId: string) => void;
  /** Bumped by the bar's fit button: back to the fitted size. */
  fitRequest: number;
  /** A card is open over this view: it takes the keys. */
  paused: boolean;
}

const MAX_K = 4;
const MIN_K = 0.3;

function focusInField(): boolean {
  const el = document.activeElement;
  return el instanceof HTMLElement && (el.isContentEditable || /^(input|textarea|select)$/i.test(el.tagName));
}

interface Bounds {
  x: number;
  y: number;
  w: number;
  h: number;
}

function blockBounds(b: BenchBlock): Bounds {
  if (b.rack) return { x: b.rack.x, y: b.rack.y - RACK_TITLE_PX, w: b.rack.w, h: b.rack.h + RACK_TITLE_PX };
  return { x: b.plate.x, y: b.plate.y - NAME_PX, w: b.plate.w, h: b.plate.h + NAME_PX + 16 };
}

function unionOf(bs: readonly Bounds[]): Bounds {
  if (bs.length === 0) return { x: 0, y: 0, w: 1, h: 1 };
  const x0 = Math.min(...bs.map((b) => b.x));
  const y0 = Math.min(...bs.map((b) => b.y));
  const x1 = Math.max(...bs.map((b) => b.x + b.w));
  const y1 = Math.max(...bs.map((b) => b.y + b.h));
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** A drag in progress: a block by its title or name, or a racked plate pulled out of its frame. */
interface Moving {
  key: string;
  /** The block's top-left at the start, and the pointer then. */
  start: Pt;
  grab: Pt;
  at: Pt;
  /** A racked device being pulled out beside its rack. */
  fromRack: string | null;
}

export function BenchView(props: BenchViewProps): JSX.Element {
  const { view, items, onItemsChange, canDraw, selected, onSelect, onBack, onConnect, onDisconnect, fitRequest, paused } = props;
  const rootRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ w: 900, h: 600 });
  const [zoomBy, setZoomBy] = useState(1);
  const [side, setSide] = useState<Side>('front');
  const [at, setAt] = useState<ReadonlyMap<string, Pt>>(new Map());
  const [beside, setBeside] = useState<ReadonlySet<string>>(new Set());
  const [moving, setMoving] = useState<Moving | null>(null);
  const [hoverPort, setHoverPort] = useState<string | null>(null);
  const [bringing, setBringing] = useState(false);

  useLayoutEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const read = () => setSize({ w: el.clientWidth, h: el.clientHeight });
    read();
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  useEffect(() => setZoomBy(1), [fitRequest]);

  const narrow = size.w < 700;
  const bench = useMemo(() => benchLayout(view, items, side, at, beside, narrow), [view, items, side, at, beside, narrow]);
  // A drag shows where the block would land; nothing is kept until it is dropped, and then only here.
  const blocks = useMemo<BenchBlock[]>(() => {
    if (!moving) return bench.blocks;
    return bench.blocks.map((b) => {
      if (b.key !== moving.key) return b;
      const dx = moving.at.x - moving.start.x;
      const dy = moving.at.y - moving.start.y;
      if (b.rack) return { ...b, rack: { ...b.rack, x: b.rack.x + dx, y: b.rack.y + dy, plates: b.rack.plates.map((p) => ({ ...p, x: p.x + dx, y: p.y + dy })) } };
      return { ...b, plate: { ...b.plate, x: b.plate.x + dx, y: b.plate.y + dy } };
    });
  }, [bench.blocks, moving]);
  const plates = useMemo(() => benchPlates({ blocks, items: bench.items }), [blocks, bench.items]);
  // A racked plate dragged out of its frame draws under the pointer until it is dropped.
  const draggedOut = useMemo<BenchPlate | null>(() => {
    if (!moving?.fromRack) return null;
    const id = moving.key.slice('chassis:'.length);
    const p = plates.find((pl) => pl.chassis.id === id);
    return p ? { ...p, x: p.x + moving.at.x - moving.start.x, y: p.y + moving.at.y - moving.start.y } : null;
  }, [moving, plates]);
  const byPort = useMemo(() => plateOfPort(plates), [plates]);

  // Fit: everything on the bench in view, with room for the bar.
  const bounds = unionOf(blocks.map(blockBounds));
  const fit = Math.min((size.w * 0.92) / bounds.w, (size.h - 120) / bounds.h, 3);
  const k = Math.max(MIN_K, Math.min(MAX_K, fit * zoomBy));
  const left = (size.w - bounds.w * k) / 2 - bounds.x * k;
  const top = Math.max(96, (size.h - bounds.h * k) / 2 + 24) - bounds.y * k;

  const toStage = useCallback(
    (clientX: number, clientY: number): Pt => {
      const r = stageRef.current?.getBoundingClientRect();
      return r ? { x: (clientX - r.left) / k, y: (clientY - r.top) / k } : { x: 0, y: 0 };
    },
    [k],
  );

  const hand = useLead(canDraw, toStage, onConnect);
  // The brief's pick (ADR-0102): a plate pushed back while a lead from one of its ports is in hand, or one a
  // colleague removed, takes the lead with it: it springs back and nothing is recorded.
  const leadFrom = hand.lead?.from ?? null;
  const springBack = hand.springBack;
  useEffect(() => {
    if (leadFrom != null && !byPort.has(leadFrom)) springBack();
  }, [leadFrom, byPort, springBack]);

  // Nothing left on the bench (all pushed back, or removed by someone else): leave it.
  useEffect(() => {
    if (bench.items.length === 0) onBack();
  }, [bench.items.length, onBack]);

  const pushBackKey = useCallback(
    (key: string) => {
      if (key.startsWith('chassis:') && beside.has(key.slice('chassis:'.length))) {
        // Out beside its rack: it goes back into its frame.
        const id = key.slice('chassis:'.length);
        setBeside((s) => new Set([...s].filter((x) => x !== id)));
        return;
      }
      if (key.startsWith('rack:')) {
        const rackId = key.slice('rack:'.length);
        const inIt = new Set(view.racks.find((r) => r.id === rackId)?.chassis.map((c) => c.id) ?? []);
        setBeside((s) => new Set([...s].filter((x) => !inIt.has(x))));
      }
      onItemsChange(pushBack(view, items, key));
    },
    [beside, items, onItemsChange, view],
  );

  // Keys: Esc closes Bring in… or leaves; Delete disconnects a selected cable or pushes a selected plate back
  // (never removes a device: nothing on the bench moves one). The bench is modal, so the canvas beneath leaves
  // Delete alone (`keyOwner.ts`); Ctrl Z is the canvas's own, as everywhere.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (paused) return;
      if (e.key === 'Escape') {
        if (e.defaultPrevented) return;
        if (bringing) setBringing(false);
        else onBack();
        e.preventDefault();
        return;
      }
      if (focusInField()) return;
      if ((e.key === 'Delete' || e.key === 'Backspace') && selected) {
        if (plainKeyIsElsewhere(e, rootRef.current)) return;
        if (selected.kind === 'cable' && canDraw && bench.blocks.length > 0) onDisconnect(selected.id);
        else if (selected.kind === 'chassis' && bench.blocks.some((b) => b.key === `chassis:${selected.id}`)) pushBackKey(`chassis:${selected.id}`);
        else if (selected.kind === 'rack' && bench.blocks.some((b) => b.key === `rack:${selected.id}`)) pushBackKey(`rack:${selected.id}`);
        else return;
        e.preventDefault();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [paused, bringing, onBack, canDraw, selected, onDisconnect, bench.blocks, pushBackKey]);

  const onWheel = (e: React.WheelEvent) => {
    if (!e.ctrlKey && !e.metaKey) return;
    setZoomBy((z) => Math.max(0.3, Math.min(6, z * (e.deltaY < 0 ? 1.1 : 1 / 1.1))));
  };

  // Moving a block by its title or name. A racked plate dragged by its name leaves its frame and stands beside
  // the rack; one beside its rack dropped back over the frame goes back in. None of it is written anywhere.
  const startMove = (e: ReactPointerEvent, key: string, origin: Pt, fromRack: string | null) => {
    e.stopPropagation();
    const grab = toStage(e.clientX, e.clientY);
    // On the window: a racked plate leaves its frame mid-drag and its name is drawn again elsewhere.
    const el = window;
    let last: Moving = { key, start: origin, grab, at: origin, fromRack };
    const move = (ev: PointerEvent) => {
      const p = toStage(ev.clientX, ev.clientY);
      last = { ...last, at: { x: origin.x + p.x - grab.x, y: origin.y + p.y - grab.y } };
      setMoving(last);
    };
    const up = () => {
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      setMoving(null);
      const moved = Math.abs(last.at.x - origin.x) + Math.abs(last.at.y - origin.y) > 4;
      if (!moved) return;
      const id = key.startsWith('chassis:') ? key.slice('chassis:'.length) : null;
      const home = id != null ? plates.find((p) => p.chassis.id === id) : undefined;
      if (fromRack != null && id != null) {
        const frame = bench.blocks.find((b) => b.key === `rack:${fromRack}`)?.rack;
        const plate = home;
        if (!frame || !plate) return;
        const centre = { x: last.at.x + plate.w / 2, y: last.at.y + plate.h / 2 };
        if (inside(centre, frame)) return; // let go over its own frame: it stays in
        setBeside((s) => new Set([...s, id]));
        setAt((m) => new Map(m).set(key, last.at));
        return;
      }
      if (id != null && beside.has(id)) {
        const rackId = view.racks.find((r) => r.chassis.some((c) => c.id === id))?.id;
        const frame = bench.blocks.find((b) => b.key === `rack:${rackId}`)?.rack;
        if (frame && home && inside({ x: last.at.x + home.w / 2, y: last.at.y + home.h / 2 }, frame)) {
          setBeside((s) => new Set([...s].filter((x) => x !== id)));
          setAt((m) => {
            const n = new Map(m);
            n.delete(key);
            return n;
          });
          return;
        }
      }
      setAt((m) => new Map(m).set(key, last.at));
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };

  const startPlateMove = (e: ReactPointerEvent, plate: JotPlate) => {
    onSelect({ kind: 'chassis', id: plate.chassis.id });
    const bp = plate as BenchPlate;
    startMove(e, `chassis:${bp.chassis.id}`, { x: bp.x, y: bp.y }, bp.rackId);
  };

  const startWire = (e: ReactPointerEvent, plate: JotPlate, portId: string) => {
    const a = portAt(plate as BenchPlate, portId);
    if (a) hand.start(e, portId, a);
    else e.stopPropagation();
  };

  const cables = benchCables(plates, view);

  const stageW = Math.max(bounds.x + bounds.w, 1);
  const stageH = Math.max(bounds.y + bounds.h, 1);
  const lead = hand.lead;

  const plateProps = (plate: BenchPlate) => ({
    plate,
    selected: selected?.kind === 'chassis' && selected.id === plate.chassis.id,
    lit: null,
    canDraw,
    onStartMove: startPlateMove,
    onStartWire: startWire,
    onMoveWire: hand.move,
    onEndWire: hand.end,
    onAddPort: () => {},
    onHoverPort: setHoverPort,
    arranging: false,
    portDrag: null,
    onStartPortDrag: () => {},
    onNudgePort: () => {},
  });

  return (
    <div className="jot bench" ref={rootRef} role="dialog" aria-modal="true" aria-label="Bench" data-testid="bench" data-side={side} onWheel={onWheel}>
      <div className="jot__bar bench__bar" onPointerDown={(e) => e.stopPropagation()}>
        <button type="button" onClick={onBack} title="Put everything back where it lives (Esc)" data-testid="bench-back">
          ← Back
        </button>
        <span className="bench__title">Bench</span>
        <span className="bench__summary" data-testid="bench-summary">
          {benchSummary(view, bench.items)} · nothing here moves them{side === 'rear' ? ' · from the rear' : ''}
        </span>
        {hoverPort !== null && <span className="jot__port">{hoverPort}</span>}
        <span className="bench__spacer" />
        <div className="bench__bring">
          <button type="button" aria-expanded={bringing} onClick={() => setBringing((b) => !b)} data-testid="bench-bring-in">
            Bring in…
          </button>
          {bringing && (
            <BringIn
              view={view}
              items={bench.items}
              onPick={(item) => {
                onItemsChange(pullOut(view, [item], bench.items));
                setBringing(false);
              }}
              onClose={() => setBringing(false)}
            />
          )}
        </div>
        <button type="button" aria-pressed={side === 'rear'} onClick={() => setSide((s) => (s === 'front' ? 'rear' : 'front'))} title="Show the rear of everything on the bench, inlets as ports" data-testid="bench-turn">
          Turn round
        </button>
      </div>

      <div className="jot__field" onPointerDown={() => onSelect(null)} onPointerMove={hand.move} onPointerUp={hand.end}>
        <div ref={stageRef} className="jot__stage" style={{ width: stageW, height: stageH, transform: `translate(${left}px, ${top}px) scale(${k})`, ['--k' as string]: k }}>
          {blocks.map((b) =>
            b.rack ? (
              <RackFrame
                key={b.key}
                frame={b.rack}
                side={side}
                selected={selected?.kind === 'rack' && selected.id === b.rack.rack.id}
                onGrab={(e) => {
                  onSelect({ kind: 'rack', id: b.rack.rack.id });
                  startMove(e, b.key, { x: b.rack.x, y: b.rack.y }, null);
                }}
                onPushBack={() => pushBackKey(b.key)}
              >
                {b.rack.plates.map((p) =>
                  draggedOut?.chassis.id === p.chassis.id ? null : <Plate key={p.chassis.id} {...plateProps(p)} testId="bench-racked" inlineName captions={false} />,
                )}
              </RackFrame>
            ) : (
              <Plate key={b.key} {...plateProps(b.plate)} testId="bench-plate" nameNote={b.plate.lives}>
                <PushBack onPush={() => pushBackKey(b.key)} name={b.plate.chassis.hostname || 'this box'} />
              </Plate>
            ),
          )}
          {draggedOut && <Plate {...plateProps(draggedOut)} testId="bench-pulling" nameNote="out beside the rack" />}

          <svg className="jot__cables" width={stageW + 2000} height={stageH + 2000} style={{ left: -1000, top: -1000 }} viewBox={`-1000 -1000 ${stageW + 2000} ${stageH + 2000}`}>
            {cables.map(({ id, cable, a, b }) => {
              const d = cablePath(a, b);
              const on = selected?.kind === 'cable' && selected.id === id;
              return (
                <g key={id} className={on ? 'jot__cable jot__cable--on' : 'jot__cable'} data-testid="bench-cable" data-cable-id={id}>
                  <path
                    d={d}
                    className="jot__cable-hit"
                    onPointerDown={(e) => {
                      e.stopPropagation();
                      onSelect({ kind: 'cable', id });
                    }}
                  />
                  <path d={d} className="jot__cable-line" style={cable?.sheath ? { stroke: SHEATH_VAR[cable.sheath] } : undefined} vectorEffect="non-scaling-stroke" />
                </g>
              );
            })}
            {lead && <line className="jot__wire" data-testid="bench-lead" x1={lead.a.x} y1={lead.a.y} x2={lead.to.x} y2={lead.to.y} vectorEffect="non-scaling-stroke" />}
          </svg>
        </div>
      </div>
    </div>
  );
}

function inside(p: Pt, frame: BenchRack): boolean {
  return p.x >= frame.x && p.x <= frame.x + frame.w && p.y >= frame.y && p.y <= frame.y + frame.h;
}

/** The small drawn cross at a plate's or rack's corner that pushes it back where it lives. */
function PushBack({ onPush, name }: { onPush: () => void; name: string }): JSX.Element {
  return (
    <button
      type="button"
      className="bench__push"
      title={`Push ${name} back where it lives (Delete)`}
      aria-label={`Push ${name} back`}
      data-testid="bench-push"
      onPointerDown={(e) => e.stopPropagation()}
      onClick={(e) => {
        e.stopPropagation();
        onPush();
      }}
    >
      <svg viewBox="0 0 10 10" aria-hidden="true">
        <path d="M2 2 L8 8 M8 2 L2 8" />
      </svg>
    </button>
  );
}

/** A rack on the bench: its title, U numbers (on the right from the rear, the frame mirrored), its rows. */
function RackFrame(props: { frame: BenchRack; side: Side; selected: boolean; onGrab: (e: ReactPointerEvent) => void; onPushBack: () => void; children: React.ReactNode }): JSX.Element {
  const { frame, side, selected, onGrab, onPushBack, children } = props;
  const label = frame.rack.label || 'Rack';
  const uX = side === 'front' ? 0 : frame.w - U_COL;
  const rowX = side === 'front' ? U_COL : 0;
  return (
    <div
      className={'bench-rack' + (selected ? ' bench-rack--selected' : '')}
      style={{ left: frame.x, top: frame.y, width: frame.w, height: frame.h }}
      data-testid="bench-rack"
    >
      <span className="bench-rack__title" onPointerDown={onGrab}>
        {label} · {frame.rack.heightU}U · {side === 'front' ? 'front' : 'rear, mirrored'}
      </span>
      <PushBack onPush={onPushBack} name={label} />
      {frame.rows.map((r) => (
        <div key={`${r.kind}-${r.topU}`} className={`bench-rack__row bench-rack__row--${r.kind}`} style={{ left: rowX, top: r.y, width: frame.w - U_COL, height: r.h }}>
          {r.text !== '' && <span className="bench-rack__row-text">{r.text}</span>}
        </div>
      ))}
      {Array.from({ length: frame.rack.heightU }, (_, i) => frame.rack.heightU - i).map((u, i) => (
        <span key={u} className="bench-rack__u" style={{ left: uX, top: i * (frame.h / frame.rack.heightU), width: U_COL, height: frame.h / frame.rack.heightU }}>
          {u}
        </span>
      ))}
      {/* Plates are placed in bench units; the frame's own offset is taken back off. */}
      <div className="bench-rack__plates" style={{ left: -frame.x, top: -frame.y }}>
        {children}
      </div>
    </div>
  );
}

/** Bring in…: find anything in the design by name and put it on the bench. */
function BringIn({ view, items, onPick, onClose }: { view: ClosetView; items: readonly BenchItem[]; onPick: (item: BenchItem) => void; onClose: () => void }): JSX.Element {
  const [q, setQ] = useState('');
  const [hi, setHi] = useState(0);
  const rows = useMemo(() => bringInRows(view, q, items), [view, q, items]);
  return (
    <div className="bench-bring" role="dialog" aria-label="Bring in" data-testid="bench-bring">
      <input
        autoFocus
        type="search"
        value={q}
        placeholder="A device, rack, shelf or wall"
        aria-label="Find something to bring in"
        onChange={(e) => {
          setQ(e.target.value);
          setHi(0);
        }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown') setHi((h) => Math.min(rows.length - 1, h + 1));
          else if (e.key === 'ArrowUp') setHi((h) => Math.max(0, h - 1));
          else if (e.key === 'Enter' && rows[hi]) onPick(rows[hi]!.item);
          else if (e.key === 'Escape') onClose();
          else return;
          e.preventDefault();
          e.stopPropagation();
        }}
      />
      <ul className="bench-bring__list">
        {rows.length === 0 ? <li className="bench-bring__none">Nothing else matches.</li> : null}
        {rows.map((r, i) => (
          <li key={itemKey(r.item)}>
            <button type="button" className={i === hi ? 'bench-bring__row bench-bring__row--on' : 'bench-bring__row'} onClick={() => onPick(r.item)} onPointerEnter={() => setHi(i)}>
              <span className="bench-bring__name">{r.name}</span>
              <span className="bench-bring__detail">{r.detail}</span>
            </button>
          </li>
        ))}
      </ul>
    </div>
  );
}
