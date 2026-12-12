// The face editor (d62, ADR-0101): a mode of the opened device. One face at a time, drawn at scale
// in millimetres through jot mode's own plate (`JotPlate.tsx`), with a palette of connectors, bays,
// marks and outline shapes, guides that snap to the other things on the face before a fine grid,
// and the selection panel. Every change is one `editFace` command, so one undo step.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type JSX, type PointerEvent as ReactPointerEvent } from 'react';

import type { PortFace } from '../../../document/compat';
import { faceWords } from '../../../document/compat';
import { OUTLINE_SHAPES, markBounds, type FaceEdit, type FaceMarkView, type MarkPlace, type NewMark, type Pt } from '../../../document/faceMarks';
import type { ChassisView } from '../../../document/view';
import { portKindFor } from '../../drawing/portGlyph';
import type { FaceplateLayout, PortBox } from '../../drawing/faceplate';
import { Plate } from '../JotPlate';
import type { JotPlate } from '../jotLayout';
import { FaceMarksLayer } from './FaceMarks';
import { FacePanel, type FacePanelModel, type SaveMeta } from './FacePanel';
import { FacePalette, FaceRuler } from './FacePalette';
import {
  EDITOR_FACES,
  FACE_DRAG_MIME,
  FACE_NAMES,
  boxKindOf,
  faceOffered,
  faceSizeOf,
  markRects,
  nextLabel,
  paletteThing,
  portRects,
  thingSize,
  type PaletteThing,
} from './faceItems';
import { snapRect, type GapMark, type Guide, type SnapRect } from './faceSnap';
import './faceEditor.css';

export interface FaceEditorProps {
  chassis: ChassisView;
  /** One change to one face; false when it was refused (the reason is shown by the caller). */
  onEdit: (face: PortFace, edit: FaceEdit) => boolean;
  onSetText: (markId: string, words: string) => void;
  onUndo: () => void;
  onRedo: () => void;
  onDone: () => void;
  /** The model this box was drawn from, and saving and signing; null where models cannot be kept. */
  model: FacePanelModel;
  /** A card is open over the editor: it takes the keys. */
  paused?: boolean;
}

/** The fine grid, millimetres. */
const GRID_MM = 1;
/** How near, in screen pixels, an edge or centre must come to line up. */
const ALIGN_PX = 6;
const MAX_K = 8;
const MIN_K = 0.3;

type ItemRect = SnapRect & { kind: 'port' | 'mark'; mark?: FaceMarkView };

interface Moving {
  ids: ReadonlySet<string>;
  dx: number;
  dy: number;
  guides: Guide[];
  gaps: GapMark[];
}

interface Ghost {
  thing: PaletteThing;
  x: number;
  y: number;
  w: number;
  h: number;
  guides: Guide[];
  gaps: GapMark[];
}

interface Resizing {
  id: string;
  mark: FaceMarkView;
  guides: Guide[];
}

function focusInField(): boolean {
  const el = document.activeElement;
  return el instanceof HTMLElement && (el.isContentEditable || /^(input|textarea|select)$/i.test(el.tagName));
}

/** A mark moved by (dx, dy): a polyline's corners go with it. */
function shifted(m: FaceMarkView, dx: number, dy: number): MarkPlace {
  const place: MarkPlace = { id: m.id, x: m.x + dx, y: m.y + dy };
  if (m.shape === 'polyline') place.points = m.points.map((p) => ({ x: p.x + dx, y: p.y + dy }));
  return place;
}

/** What a palette thing becomes when it is put down with its top-left at (x, y). */
function newMark(thing: Extract<PaletteThing, { kind: 'mark' }>, face: PortFace, x: number, y: number): NewMark {
  const size = thingSize(thing);
  const m: NewMark = { face, shape: thing.shape, x, y };
  if (thing.shape === 'light') return m;
  if (thing.shape === 'polyline') {
    m.points = [
      { x: x + size.w / 2, y: y + size.h },
      { x: x + size.w, y },
    ];
    return m;
  }
  m.w = size.w;
  m.h = size.h;
  return m;
}

export function FaceEditor(props: FaceEditorProps): JSX.Element {
  const { chassis, onEdit, onSetText, onUndo, onRedo, onDone, model, paused } = props;
  const kind = boxKindOf(chassis);
  const [face, setFace] = useState<PortFace>('front');
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [snapOn, setSnapOn] = useState(true);
  const [hand, setHand] = useState<PaletteThing | null>(null);
  const [ghost, setGhost] = useState<Ghost | null>(null);
  const [moving, setMoving] = useState<Moving | null>(null);
  const [resizing, setResizing] = useState<Resizing | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const faceRef = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState({ w: 800, h: 400 });
  /** The palette key being dragged: a drag's data cannot be read until the drop. */
  const dragKey = useRef<string | null>(null);
  /** Cancels whatever the pointer is doing (Esc). */
  const cancelDrag = useRef<(() => void) | null>(null);

  useLayoutEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const read = () => setRoom({ w: el.clientWidth, h: el.clientHeight });
    read();
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Rack gear has no sides: a face the box no longer offers falls back to the front.
  useEffect(() => {
    if (!faceOffered(kind, face)) setFace('front');
  }, [kind, face]);

  const size = faceSizeOf(chassis, face);
  const k = Math.max(MIN_K, Math.min(MAX_K, (room.w - 64) / size.w, (room.h - 72) / size.h));
  const within = Math.max(0.5, ALIGN_PX / k);

  const ports = useMemo(() => portRects(chassis, face), [chassis, face]);
  const marks = useMemo(() => markRects(chassis.marks ?? [], face), [chassis.marks, face]);
  const items = useMemo<ItemRect[]>(
    () => [...ports.map((p) => ({ id: p.id, x: p.x, y: p.y, w: p.w, h: p.h, kind: 'port' as const })), ...marks.map((m) => ({ id: m.id, x: m.x, y: m.y, w: m.w, h: m.h, kind: 'mark' as const, mark: m.mark }))],
    [ports, marks],
  );
  const itemById = useMemo(() => new Map(items.map((i) => [i.id, i])), [items]);

  // A selection only holds what is still on this face.
  useEffect(() => {
    setSelected((s) => {
      const kept = [...s].filter((id) => itemById.has(id));
      return kept.length === s.size ? s : new Set(kept);
    });
  }, [itemById]);

  const toMm = useCallback(
    (clientX: number, clientY: number): Pt => {
      const r = faceRef.current?.getBoundingClientRect();
      return r ? { x: (clientX - r.left) / k, y: (clientY - r.top) / k } : { x: 0, y: 0 };
    },
    [k],
  );

  const edit = useCallback(
    (change: FaceEdit): boolean => {
      setNotice(null);
      return onEdit(face, change);
    },
    [onEdit, face],
  );

  // ---- What is drawn while something moves -------------------------------------------------
  const shownMarks = (chassis.marks ?? []).filter((m) => m.face === face).map((m) => {
    if (resizing?.id === m.id) return resizing.mark;
    if (moving?.ids.has(m.id)) return { ...m, x: m.x + moving.dx, y: m.y + moving.dy, points: m.points.map((p) => ({ x: p.x + moving.dx, y: p.y + moving.dy })) };
    return m;
  });
  const shownPorts = ports.map((p) => (moving?.ids.has(p.id) ? { ...p, x: p.x + moving.dx, y: p.y + moving.dy } : p));

  const plate: JotPlate = useMemo(() => {
    const boxes: PortBox[] = shownPorts.map((p) => ({ id: p.id, x: p.x * k, y: p.y * k, w: p.w * k, h: p.h * k, kind: portKindFor(p.port.connector) ?? 'generic', row: 0 }));
    const layout: FaceplateLayout = { boxes, byId: new Map(boxes.map((b) => [b.id, b])), scale: 1, name: { mode: 'tab' } };
    return { chassis, x: 0, y: 0, w: size.w * k, h: size.h * k, layout, ports: shownPorts.map((p) => p.port), isDevice: true };
  }, [chassis, shownPorts, size.w, size.h, k]);

  // ---- Snapping -------------------------------------------------------------------------
  const snapAt = useCallback(
    (at: { x: number; y: number; w: number; h: number }, skip: ReadonlySet<string>, free: boolean) =>
      snapRect(at, items.filter((i) => !skip.has(i.id)), { grid: GRID_MM, within, bounds: size, free: free || !snapOn }),
    [items, within, size, snapOn],
  );

  // ---- Putting a thing down: from the palette by drag, or held in hand and clicked -----------
  const ghostFor = useCallback(
    (thing: PaletteThing, clientX: number, clientY: number, free: boolean): Ghost => {
      const sz = thingSize(thing);
      const p = toMm(clientX, clientY);
      const s = snapAt({ x: p.x - sz.w / 2, y: p.y - sz.h / 2, w: sz.w, h: sz.h }, new Set(), free);
      return { thing, x: s.x, y: s.y, w: sz.w, h: sz.h, guides: s.guides, gaps: s.gaps };
    },
    [toMm, snapAt],
  );

  const putDown = useCallback(
    (g: Ghost) => {
      if (g.thing.kind === 'port') {
        const label = nextLabel(new Set(chassis.ports.map((p) => p.label)), g.thing.prefix);
        const port = { label, connector: g.thing.connector, x: g.x + g.w / 2, y: g.y + g.h / 2, ...(g.thing.service ? { service: g.thing.service } : {}) };
        edit({ addPorts: [port] });
      } else if (kind === 'free' && (g.thing.shape === 'rect' || g.thing.shape === 'rounded') && !marks.some((m) => OUTLINE_SHAPES.includes(m.mark.shape))) {
        // A free-standing face's first outline is the face itself: it starts the size the face is now,
        // and its corner handle then sizes the box.
        edit({ addMarks: [{ face, shape: g.thing.shape, x: 0, y: 0, w: size.w, h: size.h }] });
      } else edit({ addMarks: [newMark(g.thing, face, g.x, g.y)] });
    },
    [chassis.ports, edit, face, kind, marks, size.w, size.h],
  );

  const pickUp = (key: string) => {
    const t = paletteThing(key);
    setHand(t ?? null);
    setGhost(null);
    setSelected(new Set());
  };

  // ---- Moving the selection ---------------------------------------------------------------
  const startMove = (e: ReactPointerEvent, id: string) => {
    e.stopPropagation();
    if (hand) return;
    const add = e.shiftKey;
    let ids: ReadonlySet<string>;
    if (add) {
      const next = new Set(selected);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      setSelected(next);
      return;
    }
    if (selected.has(id)) ids = selected;
    else {
      ids = new Set([id]);
      setSelected(ids);
    }
    const group = [...ids].map((i) => itemById.get(i)).filter((i): i is ItemRect => i !== undefined);
    if (group.length === 0) return;
    const x0 = Math.min(...group.map((g) => g.x));
    const y0 = Math.min(...group.map((g) => g.y));
    const bounds = { x: x0, y: y0, w: Math.max(...group.map((g) => g.x + g.w)) - x0, h: Math.max(...group.map((g) => g.y + g.h)) - y0 };
    const grab = toMm(e.clientX, e.clientY);
    let last: Moving | null = null;
    const move = (ev: PointerEvent) => {
      const p = toMm(ev.clientX, ev.clientY);
      const s = snapAt({ ...bounds, x: bounds.x + p.x - grab.x, y: bounds.y + p.y - grab.y }, ids, ev.ctrlKey || ev.metaKey);
      last = { ids, dx: s.x - bounds.x, dy: s.y - bounds.y, guides: s.guides, gaps: s.gaps };
      setMoving(last);
    };
    const stop = () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', cancel);
      cancelDrag.current = null;
      setMoving(null);
    };
    const up = () => {
      stop();
      const m = last;
      if (!m || Math.abs(m.dx) + Math.abs(m.dy) < 0.25) return;
      moveBy([...ids], m.dx, m.dy);
    };
    const cancel = () => stop();
    cancelDrag.current = cancel;
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', cancel);
  };

  const moveBy = (ids: readonly string[], dx: number, dy: number) => {
    const movePorts = ports.filter((p) => ids.includes(p.id)).map((p) => ({ id: p.id, x: p.x + p.w / 2 + dx, y: p.y + p.h / 2 + dy }));
    const placeMarks = marks.filter((m) => ids.includes(m.id)).map((m) => shifted(m.mark, dx, dy));
    edit({ movePorts, placeMarks });
  };

  // ---- Pulling a mark's handle ------------------------------------------------------------
  const startHandle = (e: ReactPointerEvent, m: FaceMarkView, handle: number) => {
    e.stopPropagation();
    const others = items.filter((i) => i.id !== m.id);
    let last: FaceMarkView | null = null;
    const pull = (ev: PointerEvent) => {
      const p = toMm(ev.clientX, ev.clientY);
      const s = snapRect({ x: p.x, y: p.y, w: 0, h: 0 }, others, { grid: GRID_MM, within, bounds: size, free: ev.ctrlKey || ev.metaKey || !snapOn });
      let next: FaceMarkView;
      if (m.shape === 'polyline') next = { ...m, points: m.points.map((q, i) => (i === handle ? { x: s.x, y: s.y } : q)) };
      else if (m.shape === 'line') {
        // A line runs across or down the face, whichever the pull is nearer; pulled back past its
        // start, the start moves to the other end.
        const across = Math.abs(s.x - m.x) >= Math.abs(s.y - m.y);
        const far = across ? { x: s.x, y: m.y } : { x: m.x, y: s.y };
        const start = { x: Math.min(m.x, far.x), y: Math.min(m.y, far.y) };
        next = { ...m, x: start.x, y: start.y, w: Math.abs(far.x - m.x), h: Math.abs(far.y - m.y) };
      } else next = { ...m, w: Math.max(2, s.x - m.x), h: Math.max(2, s.y - m.y) };
      last = next;
      setResizing({ id: m.id, mark: next, guides: s.guides });
    };
    const stop = () => {
      window.removeEventListener('pointermove', pull);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', stop);
      cancelDrag.current = null;
      setResizing(null);
    };
    const up = () => {
      stop();
      if (!last) return;
      const place: MarkPlace = { id: m.id, x: last.x, y: last.y };
      if (last.w !== null) place.w = last.w;
      if (last.h !== null) place.h = last.h;
      if (m.shape === 'polyline') place.points = last.points;
      edit({ placeMarks: [place] });
    };
    cancelDrag.current = stop;
    window.addEventListener('pointermove', pull);
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', stop);
  };

  // ---- Taking things off ------------------------------------------------------------------
  const removeSelected = useCallback(() => {
    if (selected.size === 0) return;
    const ids = [...selected];
    const cabled = ports.filter((p) => ids.includes(p.id) && p.port.cable != null).map((p) => p.port.label);
    if (cabled.length > 0) {
      setNotice(`${cabled.join(', ')} ${cabled.length === 1 ? 'has a cable' : 'have cables'}. Take the cable off first; nothing was removed.`);
      return;
    }
    if (edit({ removePorts: ports.filter((p) => ids.includes(p.id)).map((p) => p.id), removeMarks: marks.filter((m) => ids.includes(m.id)).map((m) => m.id) })) setSelected(new Set());
  }, [selected, ports, marks, edit]);

  // ---- Keys -------------------------------------------------------------------------------
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (paused || focusInField()) return;
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        if (cancelDrag.current) cancelDrag.current();
        else if (hand) {
          setHand(null);
          setGhost(null);
        } else if (selected.size > 0) setSelected(new Set());
        else onDone();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'z') {
        e.preventDefault();
        (e.shiftKey ? onRedo : onUndo)();
        return;
      }
      if (e.key === 'Delete' || e.key === 'Backspace') {
        if (selected.size === 0) return;
        e.preventDefault();
        removeSelected();
        return;
      }
      const dir = ({ ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] } as Record<string, [number, number]>)[e.key];
      if (dir && selected.size > 0) {
        e.preventDefault();
        const step = e.shiftKey ? 10 : GRID_MM;
        moveBy([...selected], dir[0] * step, dir[1] * step);
      }
    };
    // Capture: the editor is the top thing while it is open, so jot mode's own keys stay out of it.
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  // ---- The stage's own pointer and drop handling --------------------------------------------
  const onStagePointerMove = (e: ReactPointerEvent) => {
    if (hand) setGhost(ghostFor(hand, e.clientX, e.clientY, e.ctrlKey || e.metaKey));
  };
  const onStagePointerDown = (e: ReactPointerEvent) => {
    if (hand) {
      e.preventDefault();
      e.stopPropagation();
      const g = ghostFor(hand, e.clientX, e.clientY, e.ctrlKey || e.metaKey);
      if (g.x + g.w >= 0 && g.y + g.h >= 0) putDown(g);
      return;
    }
    setSelected(new Set());
  };
  const onDragOver = (e: React.DragEvent) => {
    if (!e.dataTransfer.types.includes(FACE_DRAG_MIME)) return;
    e.preventDefault();
    const t = dragKey.current ? paletteThing(dragKey.current) : undefined;
    if (t) setGhost(ghostFor(t, e.clientX, e.clientY, e.ctrlKey || e.metaKey));
  };
  const onDrop = (e: React.DragEvent) => {
    if (!e.dataTransfer.types.includes(FACE_DRAG_MIME)) return;
    e.preventDefault();
    const t = paletteThing(e.dataTransfer.getData(FACE_DRAG_MIME));
    dragKey.current = null;
    setGhost(null);
    if (t) putDown(ghostFor(t, e.clientX, e.clientY, e.ctrlKey || e.metaKey));
  };

  const guides = moving?.guides ?? resizing?.guides ?? ghost?.guides ?? [];
  const gaps = moving?.gaps ?? ghost?.gaps ?? [];
  const onePx = 1 / k;
  const selectedRects = [...selected].map((id) => {
    const m = shownMarks.find((x) => x.id === id);
    if (m) return { id, ...markBounds(m) };
    return shownPorts.find((p) => p.id === id);
  });
  const hostname = chassis.hostname || 'this box';

  return (
    <div className="face-editor" data-testid="face-editor">
      <div className="face-editor__top">
        <button type="button" className="btn btn-quiet" title="Back to the device (Esc)" onClick={onDone}>
          ← Back
        </button>
        <span className="face-editor__title">Drawing {chassis.hostname || 'unnamed'}</span>
        <span className="btn-group" role="group" aria-label="Face">
          {EDITOR_FACES.map((f) => (
            <button key={f} type="button" aria-pressed={face === f} disabled={!faceOffered(kind, f)} onClick={() => setFace(f)}>
              {FACE_NAMES[f]}
            </button>
          ))}
        </span>
        {kind === 'rack' && <span className="face-editor__aside">rack gear has no sides</span>}
        <span className="face-editor__spacer" />
        <button type="button" className="btn" aria-pressed={snapOn} title="Snap to guides, then a fine grid. Hold Ctrl to place freely." onClick={() => setSnapOn((v) => !v)}>
          Snap
          {snapOn && (
            <svg className="face-editor__tick" viewBox="0 0 10 10" aria-hidden="true">
              <path d="M1.5 5.5 L4 8 L8.5 2" />
            </svg>
          )}
        </button>
        <button type="button" className="btn btn-main" onClick={onDone}>
          Done
        </button>
      </div>

      <FacePalette
        hand={hand?.key ?? null}
        onPick={(key) => (hand?.key === key ? setHand(null) : pickUp(key))}
        onDragStart={(key) => {
          dragKey.current = key;
          setHand(null);
        }}
        onDragEnd={() => {
          dragKey.current = null;
          setGhost(null);
        }}
      />

      <div className="face-editor__stage" ref={stageRef} onPointerMove={onStagePointerMove} onPointerDown={onStagePointerDown} onPointerLeave={() => hand && setGhost(null)} onDragOver={onDragOver} onDrop={onDrop} onDragLeave={(e) => e.currentTarget === e.target && setGhost(null)}>
        <div className="face-editor__holder" style={{ width: size.w * k, height: size.h * k }}>
          <FaceRuler mm={size.w} k={k} />
          <div ref={faceRef} className={'face-editor__face' + (kind === 'free' ? ' face-editor__face--free' : '') + (hand ? ' face-editor__face--hand' : '') + (moving ? ' face-editor__face--moving' : '')} style={{ width: size.w * k, height: size.h * k }} data-testid="face-editor-face" data-face={face}>
            <Plate
              plate={plate}
              selected={false}
              lit={null}
              canDraw
              onStartMove={(e) => e.stopPropagation()}
              onStartWire={(e) => e.stopPropagation()}
              onMoveWire={() => {}}
              onEndWire={() => {}}
              onAddPort={() => {}}
              onHoverPort={() => {}}
              arranging
              portDrag={null}
              onStartPortDrag={(e, _p, box) => startMove(e, box.id)}
              onNudgePort={() => {}}
              testId="face-editor-plate"
            >
              <div className="face-editor__marks">
                <FaceMarksLayer marks={shownMarks} size={size} selected={selected} onPress={(e, m) => startMove(e, m.id)} onHandle={startHandle} onePx={onePx} />
              </div>
              <svg className="face-editor__over" viewBox={`0 0 ${size.w} ${size.h}`} preserveAspectRatio="none" aria-hidden="true">
                {selectedRects.map((r) => r && <rect key={r.id} x={r.x - 1.5 * onePx} y={r.y - 1.5 * onePx} width={r.w + 3 * onePx} height={r.h + 3 * onePx} className="face-editor__sel" vectorEffect="non-scaling-stroke" />)}
                {guides.map((g, i) =>
                  g.axis === 'v' ? (
                    <line key={`g${i}`} x1={g.at} x2={g.at} y1={g.from} y2={g.to} className="face-editor__guide" vectorEffect="non-scaling-stroke" data-guide={g.why} />
                  ) : (
                    <line key={`g${i}`} y1={g.at} y2={g.at} x1={g.from} x2={g.to} className="face-editor__guide" vectorEffect="non-scaling-stroke" data-guide={g.why} />
                  ),
                )}
                {gaps.flatMap((gm, i) =>
                  gm.spans.map((s, j) =>
                    gm.axis === 'x' ? (
                      <GapBracket key={`p${i}.${j}`} x1={s.start} y1={s.cross} x2={s.end} y2={s.cross} tick={4 * onePx} />
                    ) : (
                      <GapBracket key={`p${i}.${j}`} x1={s.cross} y1={s.start} x2={s.cross} y2={s.end} tick={4 * onePx} />
                    ),
                  ),
                )}
                {ghost && <rect x={ghost.x} y={ghost.y} width={ghost.w} height={ghost.h} className="face-editor__ghost" vectorEffect="non-scaling-stroke" />}
              </svg>
            </Plate>
          </div>
          <span className="face-editor__height">{`${Math.round(size.h * 10) / 10} mm`}</span>
        </div>
        {hand && (
          <p className="face-editor__hint" role="status">
            <b>{hand.label}, in hand.</b> {hand.kind === 'port' ? `Click to add a port to ${hostname} on its ${faceWords(face).toLowerCase()}.` : `Click to draw it on the ${faceWords(face).toLowerCase()}.`} Guides show what it lines up with. Hold Ctrl to place it freely. Esc drops it.
          </p>
        )}
        {notice && (
          <p className="face-editor__notice" role="alert">
            {notice}
          </p>
        )}
      </div>

      <FacePanel
        chassis={chassis}
        face={face}
        kind={kind}
        size={size}
        selectedIds={selected}
        ports={ports}
        marks={marks.map((m) => m.mark)}
        onLayOut={(moves) => edit({ movePorts: moves })}
        onSetText={onSetText}
        onPlaceMark={(place) => edit({ placeMarks: [place] })}
        model={model}
      />
    </div>
  );
}

/** A repeated gap: a line between the two things with a short tick at each end, so it meets both. */
function GapBracket({ x1, y1, x2, y2, tick }: { x1: number; y1: number; x2: number; y2: number; tick: number }): JSX.Element {
  const across = y1 === y2;
  return (
    <g className="face-editor__gap" data-gap="">
      <line x1={x1} y1={y1} x2={x2} y2={y2} vectorEffect="non-scaling-stroke" />
      {across ? (
        <>
          <line x1={x1} x2={x1} y1={y1 - tick} y2={y1 + tick} vectorEffect="non-scaling-stroke" />
          <line x1={x2} x2={x2} y1={y2 - tick} y2={y2 + tick} vectorEffect="non-scaling-stroke" />
        </>
      ) : (
        <>
          <line y1={y1} y2={y1} x1={x1 - tick} x2={x1 + tick} vectorEffect="non-scaling-stroke" />
          <line y1={y2} y2={y2} x1={x2 - tick} x2={x2 + tick} vectorEffect="non-scaling-stroke" />
        </>
      )}
    </g>
  );
}

export type { SaveMeta };
