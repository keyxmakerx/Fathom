// A catalogue version of a drawn model, drawn from the version's own content (d62, ADR-0101). The
// Sign view shows this, not the opened box: a Steward vouches for what the catalogue holds, which is
// what every box placed from it will get.
import type { JSX } from 'react';

import { PORT_FACE_VALUES, type PortFace } from '../../../document/compat';
import { BAY_SHAPES, connectorMm, faceSizeMm, markBounds, parsePoints, type Drawing, type DrawnMark } from '../../../document/faceMarks';
import { connectorName } from '../../drawing/faceplate';
import { FACE_NAMES, faceSummary } from './faceItems';

function asView(face: PortFace, m: DrawnMark) {
  return { face, shape: m.shape, x: m.x_mm, y: m.y_mm, w: m.w_mm ?? null, h: m.h_mm ?? null, points: parsePoints(m.points) };
}

/** One face, scaled into a fixed-width box: its outline, its marks and its ports. */
function FaceSketch({ drawing, face }: { drawing: Drawing; face: PortFace }): JSX.Element {
  const f = drawing.faces[face]!;
  const marks = f.marks.map((m) => asView(face, m));
  const size = faceSizeMm(drawing.kind, drawing.height_u ?? 1, face, marks);
  return (
    <svg className="drawing-preview__face" viewBox={`0 0 ${size.w} ${size.h}`} preserveAspectRatio="xMinYMin meet" role="img" aria-label={`${FACE_NAMES[face]} face`}>
      <rect x={0} y={0} width={size.w} height={size.h} className="drawing-preview__plate" vectorEffect="non-scaling-stroke" />
      {marks.map((m, i) => {
        if (m.shape === 'line') return <line key={i} x1={m.x} y1={m.y} x2={m.x + (m.w ?? 0)} y2={m.y + (m.h ?? 0)} className="drawing-preview__mark" vectorEffect="non-scaling-stroke" />;
        if (m.shape === 'polyline') return <polyline key={i} points={[{ x: m.x, y: m.y }, ...m.points].map((p) => `${p.x},${p.y}`).join(' ')} className="drawing-preview__mark" vectorEffect="non-scaling-stroke" />;
        if (m.shape === 'label') return null;
        const b = markBounds(m);
        return <rect key={i} x={b.x} y={b.y} width={b.w} height={b.h} rx={m.shape === 'rounded' || m.shape === 'light' ? Math.min(b.w, b.h) / 2 : 0} className="drawing-preview__mark" vectorEffect="non-scaling-stroke" />;
      })}
      {f.ports.map((p) => {
        const c = connectorMm(p.connector);
        return <rect key={p.label} x={p.x_mm - c.w / 2} y={p.y_mm - c.h / 2} width={c.w} height={c.h} className="drawing-preview__port" />;
      })}
    </svg>
  );
}

export function DrawingPreview({ drawing, version }: { drawing: Drawing; version: number }): JSX.Element {
  const faces = PORT_FACE_VALUES.filter((f) => {
    const face = drawing.faces[f];
    return face !== undefined && face.ports.length + face.marks.length > 0;
  });
  return (
    <figure className="drawing-preview" data-testid="drawing-preview">
      <figcaption className="face-panel__quiet">
        Version {version} as the catalogue holds it{drawing.vendor ? `, ${drawing.vendor}` : ''}:
      </figcaption>
      {faces.length === 0 && <p className="face-panel__quiet">Nothing is drawn on it.</p>}
      {faces.map((f) => {
        const face = drawing.faces[f]!;
        const bays = BAY_SHAPES.flatMap((s) => {
          const n = face.marks.filter((m) => m.shape === s).length;
          return n === 0 ? [] : [`${n} ${s === 'psu_bay' ? 'PSU bay' : s === 'card_bay' ? 'card slot' : 'drive bay'}${n === 1 ? '' : 's'}`];
        });
        const words = [faceSummary(face.ports, connectorName), ...bays].filter((w) => w !== '').join(' · ');
        return (
          <div key={f} className="drawing-preview__row">
            <span className="drawing-preview__name">{FACE_NAMES[f]}</span>
            <FaceSketch drawing={drawing} face={f} />
            <span className="face-panel__quiet">{words || 'outline only'}</span>
          </div>
        );
      })}
      <p className={'face-panel__quiet' + (drawing.cite ? '' : ' drawing-preview__nocite')}>
        {drawing.cite ? (
          <>
            From: {drawing.cite}
            {drawing.read_on ? `, read on ${drawing.read_on}` : ''}.
          </>
        ) : (
          'No citation: nothing says where this drawing comes from.'
        )}
      </p>
    </figure>
  );
}
