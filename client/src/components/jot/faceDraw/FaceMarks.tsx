// The marks on one face, drawn in millimetres (d62, ADR-0101): outline shapes as lines, a status light,
// a fan grille, a label, and the three bays. Drawn glyphs only, never emoji. One SVG laid over the
// plate whose view box is the face in millimetres, so a mark sits where its numbers say.
import type { JSX, PointerEvent as ReactPointerEvent } from 'react';

import { markBounds, type FaceMarkView } from '../../../document/faceMarks';

const BAY_WORDS: Record<string, string> = { psu_bay: 'PSU bay', card_bay: 'card slot', drive_bay: 'drive bay' };

/** One mark. `filled` names the part in a bay, null says it stands empty, undefined says nothing. */
export function MarkShape({ m, filled }: { m: FaceMarkView; filled?: string | null }): JSX.Element {
  const b = markBounds(m);
  switch (m.shape) {
    case 'rect':
      return <rect x={b.x} y={b.y} width={b.w} height={b.h} className="face-mark__line" />;
    case 'rounded':
      return <rect x={b.x} y={b.y} width={b.w} height={b.h} rx={Math.min(12, b.w / 4, b.h / 4)} className="face-mark__line" />;
    case 'line':
      return <line x1={m.x} y1={m.y} x2={m.x + (m.w ?? 0)} y2={m.y + (m.h ?? 0)} className="face-mark__line" />;
    case 'polyline':
      return <polyline points={[{ x: m.x, y: m.y }, ...m.points].map((p) => `${p.x},${p.y}`).join(' ')} className="face-mark__line" fill="none" />;
    case 'light':
      return <circle cx={m.x + 1.5} cy={m.y + 1.5} r={1.5} className="face-mark__light" />;
    case 'fan': {
      const r = Math.min(b.w, b.h) / 2;
      const cx = b.x + b.w / 2;
      const cy = b.y + b.h / 2;
      return (
        <g className="face-mark__fan">
          <circle cx={cx} cy={cy} r={r} className="face-mark__line" />
          <circle cx={cx} cy={cy} r={r * 0.8} className="face-mark__line" />
          {[-0.5, -0.25, 0, 0.25, 0.5].map((f) => {
            const dy = f * r * 1.6;
            const dx = Math.sqrt(Math.max(0, (r * 0.8) ** 2 - dy ** 2));
            return <line key={f} x1={cx - dx} y1={cy + dy} x2={cx + dx} y2={cy + dy} className="face-mark__thin" />;
          })}
        </g>
      );
    }
    case 'label':
      return (
        <text x={b.x} y={b.y + b.h * 0.8} className="face-mark__text" style={{ fontSize: b.h }}>
          {m.text ?? 'label'}
        </text>
      );
    default: {
      // A bay: its outline, dashed while it stands empty, and its slot name.
      const words = m.text ?? BAY_WORDS[m.shape] ?? 'bay';
      return (
        <g className={filled ? 'face-mark__bay face-mark__bay--filled' : 'face-mark__bay'}>
          <rect x={b.x} y={b.y} width={b.w} height={b.h} className="face-mark__line" />
          {m.shape === 'psu_bay' && <PowerInlet x={b.x + b.w - 14} y={b.y + b.h / 2 - 5} />}
          <text x={b.x + 2} y={b.y + Math.min(b.h - 2, 8)} className="face-mark__text" style={{ fontSize: Math.min(6, b.h * 0.4) }}>
            {filled === undefined ? words : filled ? `${words} · ${filled}` : `${words} · empty`}
          </text>
        </g>
      );
    }
  }
}

/** The C14 inlet as a drawn glyph: the keyed outline with its three pins. */
export function PowerInlet({ x, y }: { x: number; y: number }): JSX.Element {
  return (
    <g className="face-mark__inlet">
      <path d={`M${x + 2},${y} H${x + 10} L${x + 12},${y + 3} V${y + 10} H${x} V${y + 3} Z`} className="face-mark__thin" />
      <line x1={x + 3} y1={y + 6} x2={x + 3} y2={y + 8} className="face-mark__thin" />
      <line x1={x + 6} y1={y + 3} x2={x + 6} y2={y + 5} className="face-mark__thin" />
      <line x1={x + 9} y1={y + 6} x2={x + 9} y2={y + 8} className="face-mark__thin" />
    </g>
  );
}

/** Every mark on a face, each pressable to select and drag when the face can be drawn on. */
export function FaceMarksLayer(props: {
  marks: readonly FaceMarkView[];
  size: { w: number; h: number };
  selected: ReadonlySet<string>;
  filled?: (m: FaceMarkView) => string | null | undefined;
  onPress?: (e: ReactPointerEvent, m: FaceMarkView) => void;
  onHandle?: (e: ReactPointerEvent, m: FaceMarkView, handle: number) => void;
  /** One screen pixel in millimetres, so a handle stays a steady size at every zoom. */
  onePx?: number;
}): JSX.Element {
  const { marks, size, selected, filled, onPress, onHandle, onePx = 0.5 } = props;
  const hs = 8 * onePx;
  return (
    <svg className="face-marks" viewBox={`0 0 ${size.w} ${size.h}`} preserveAspectRatio="none" aria-hidden="true">
      {marks.map((m) => {
        const on = selected.has(m.id);
        return (
          <g key={m.id} data-face-mark={m.id} className={on ? 'face-mark face-mark--on' : 'face-mark'} onPointerDown={onPress ? (e) => onPress(e, m) : undefined}>
            <HitArea m={m} />
            <MarkShape m={m} filled={filled?.(m)} />
            {on && onHandle && handlesOf(m).map((h, i) => <rect key={i} x={h.x - hs / 2} y={h.y - hs / 2} width={hs} height={hs} className="face-mark__handle" data-face-handle={i} onPointerDown={(e) => onHandle(e, m, i)} />)}
          </g>
        );
      })}
    </svg>
  );
}

/** Where a mark can be pressed. An outline is pressed on its line only, so the ports and marks inside
 * it stay reachable; everything else on its whole area. Wide and clear, so a thin line is easy to take. */
function HitArea({ m }: { m: FaceMarkView }): JSX.Element {
  const b = markBounds(m);
  switch (m.shape) {
    case 'rect':
    case 'rounded':
      return <rect x={b.x} y={b.y} width={b.w} height={b.h} className="face-mark__hit face-mark__hit--edge" />;
    case 'line':
      return <line x1={m.x} y1={m.y} x2={m.x + (m.w ?? 0)} y2={m.y + (m.h ?? 0)} className="face-mark__hit face-mark__hit--edge" />;
    case 'polyline':
      return <polyline points={[{ x: m.x, y: m.y }, ...m.points].map((p) => `${p.x},${p.y}`).join(' ')} className="face-mark__hit face-mark__hit--edge" />;
    default:
      return <rect x={b.x - 1} y={b.y - 1} width={b.w + 2} height={b.h + 2} className="face-mark__hit" />;
  }
}

/** Where a selected mark can be pulled: a shape's far corner, a line's far end, every polyline corner. */
export function handlesOf(m: FaceMarkView): Array<{ x: number; y: number }> {
  if (m.shape === 'light' || m.shape === 'label') return [];
  if (m.shape === 'line') return [{ x: m.x + (m.w ?? 0), y: m.y + (m.h ?? 0) }];
  if (m.shape === 'polyline') return m.points;
  const b = markBounds(m);
  return [{ x: b.x + b.w, y: b.y + b.h }];
}
