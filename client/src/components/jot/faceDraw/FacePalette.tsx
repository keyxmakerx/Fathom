// The face editor's palette and millimetre ruler (d62, ADR-0101). Every icon is a drawn glyph: the
// port glyphs jot mode and the canvas draw, and small line drawings for the bays, marks and shapes.
import type { JSX } from 'react';

import type { MarkShape } from '../../../document/faceMarks';
import { PORT_GLYPHS } from '../../ports';
import { portKindFor } from '../../drawing/portGlyph';
import { FACE_DRAG_MIME, PALETTE, type PaletteThing } from './faceItems';

export function FacePalette(props: {
  /** The key of the thing held in hand, if any. */
  hand: string | null;
  onPick: (key: string) => void;
  onDragStart: (key: string) => void;
  onDragEnd: () => void;
}): JSX.Element {
  const { hand, onPick, onDragStart, onDragEnd } = props;
  return (
    <nav className="face-palette" aria-label="Things to draw" onPointerDown={(e) => e.stopPropagation()}>
      {PALETTE.map((group) => (
        <section key={group.heading} className="face-palette__group">
          <h3 className="face-palette__head">{group.heading}</h3>
          {group.things.map((t) => (
            <button
              key={t.key}
              type="button"
              className="face-palette__item"
              aria-pressed={hand === t.key}
              draggable
              data-palette={t.key}
              title={`Drag onto the face, or click to take ${t.label} in hand`}
              onClick={() => onPick(t.key)}
              onDragStart={(e) => {
                e.dataTransfer.setData(FACE_DRAG_MIME, t.key);
                e.dataTransfer.effectAllowed = 'copy';
                onDragStart(t.key);
              }}
              onDragEnd={onDragEnd}
            >
              <span className="face-palette__glyph">
                <ThingGlyph t={t} />
              </span>
              <span>{t.label}</span>
            </button>
          ))}
        </section>
      ))}
    </nav>
  );
}

function ThingGlyph({ t }: { t: PaletteThing }): JSX.Element {
  if (t.kind === 'port') {
    const Glyph = PORT_GLYPHS[portKindFor(t.connector) ?? 'generic'];
    return <Glyph cabled={false} />;
  }
  return <ShapeGlyph shape={t.shape} />;
}

/** A 20 by 14 line drawing of a mark. */
function ShapeGlyph({ shape }: { shape: MarkShape }): JSX.Element {
  const body = ((): JSX.Element => {
    switch (shape) {
      case 'rect':
        return <rect x={2} y={2} width={16} height={10} />;
      case 'rounded':
        return <rect x={2} y={2} width={16} height={10} rx={3} />;
      case 'line':
        return <line x1={2} y1={7} x2={18} y2={7} />;
      case 'polyline':
        return <polyline points="2,11 7,3 12,11 18,3" fill="none" />;
      case 'light':
        return <circle cx={10} cy={7} r={2.5} className="face-palette__fill" />;
      case 'fan':
        return (
          <>
            <circle cx={10} cy={7} r={5.5} />
            <line x1={6} y1={5} x2={14} y2={5} />
            <line x1={5} y1={7} x2={15} y2={7} />
            <line x1={6} y1={9} x2={14} y2={9} />
          </>
        );
      case 'label':
        return (
          <>
            <line x1={3} y1={5} x2={17} y2={5} />
            <line x1={3} y1={9} x2={12} y2={9} />
          </>
        );
      case 'psu_bay':
        return (
          <>
            <rect x={2} y={2} width={16} height={10} strokeDasharray="2 1.5" />
            <path d="M8 5 H12 L13 6.5 V10 H7 V6.5 Z" />
          </>
        );
      case 'card_bay':
        return <rect x={2} y={4} width={16} height={6} strokeDasharray="2 1.5" />;
      default:
        return (
          <>
            <rect x={2} y={3} width={16} height={8} strokeDasharray="2 1.5" />
            <line x1={14} y1={7} x2={16} y2={7} />
          </>
        );
    }
  })();
  return (
    <svg className="face-palette__shape" viewBox="0 0 20 14" aria-hidden="true">
      {body}
    </svg>
  );
}

/** Ruler steps, millimetres: the first that leaves room for its numbers wins. */
const STEPS = [5, 10, 20, 50, 100, 200, 500, 1000];

/** A millimetre ruler along the top of the face: labelled marks, small ones between, and the width at the end. */
export function FaceRuler({ mm, k }: { mm: number; k: number }): JSX.Element {
  const major = STEPS.find((s) => s * k >= 70) ?? 1000;
  const minor = major / 5;
  const ticks: Array<{ at: number; big: boolean }> = [];
  for (let at = 0; at <= mm + 1e-6; at += minor) ticks.push({ at, big: Math.abs(at / major - Math.round(at / major)) < 1e-6 });
  const width = `${Math.round(mm * 10) / 10} mm`;
  return (
    <svg className="face-ruler" width={mm * k} height={22} aria-label={`Ruler, ${width} across`} role="img">
      <line x1={0} y1={21.5} x2={mm * k} y2={21.5} className="face-ruler__base" />
      {ticks.map(({ at, big }) => (
        <line key={at} x1={at * k + 0.5} x2={at * k + 0.5} y1={big ? 13 : 17} y2={22} className="face-ruler__tick" />
      ))}
      {ticks
        .filter((t) => t.big && t.at > 0 && (mm - t.at) * k > 90)
        .map(({ at }) => (
          <text key={at} x={at * k} y={10} className="face-ruler__num" textAnchor="middle">
            {at}
          </text>
        ))}
      <text x={0} y={10} className="face-ruler__num">
        0
      </text>
      <text x={mm * k} y={10} className="face-ruler__num" textAnchor="end">
        {width}
      </text>
      <line x1={mm * k - 0.5} x2={mm * k - 0.5} y1={13} y2={22} className="face-ruler__tick" />
    </svg>
  );
}
