import { describe, expect, it } from 'vitest';

import { addFreeBoxDoc } from '../components/racks/freeActions';
import { connectOneEnd } from './cables';
import { addSketchPortRange } from './commands';
import {
  addMarks,
  applyDrawing,
  captureDrawing,
  drawnModelOf,
  faceSizeMm,
  marksOf,
  planUpdate,
  placeMarks,
  removeMarks,
  setMarkText,
  UpdateNeedsChoiceError,
  type Drawing,
} from './faceMarks';
import { edgesIn, edgesOut, emptyDocument, findNode, readPhysicalPortFields, type Document } from './model';

function box(ports = 0): { doc: Document; chassisId: string } {
  const made = addFreeBoxDoc(emptyDocument(), null, 0, 0, undefined);
  const doc = ports > 0 ? addSketchPortRange(made.doc, made.chassisId, { labelPrefix: 'igc', first: 0, last: ports - 1, connector: 'rj45', face: 'front' }) : made.doc;
  return { doc, chassisId: made.chassisId };
}

const portByLabel = (doc: Document, chassisId: string, label: string) =>
  edgesOut(doc, chassisId, 'HasPort')
    .map((e) => findNode(doc, e.to)!)
    .find((n) => n.absentSince === undefined && readPhysicalPortFields(n).label === label);

const RACK = { kind: 'rack' as const, heightU: 1 };

describe('marks drawn on a face (schema 0.43)', () => {
  it('draws, moves, names and removes marks, one undo step each', () => {
    const { doc, chassisId } = box();
    const drawn = addMarks(doc, chassisId, [
      { face: 'front', shape: 'fan', x: 300, y: 2 },
      { face: 'rear', shape: 'psu_bay', x: 10, y: 2, w: 50, h: 40, text: 'PSU 1' },
    ]);
    expect(drawn.batches.length).toBe(doc.batches.length + 1);
    const byShape = (d: Document, shape: string) => marksOf(d, chassisId).find((m) => m.shape === shape);
    const fan = byShape(drawn, 'fan');
    const bay = byShape(drawn, 'psu_bay');
    expect(fan).toMatchObject({ face: 'front', shape: 'fan', x: 300, y: 2, w: null });
    expect(bay).toMatchObject({ shape: 'psu_bay', text: 'PSU 1', w: 50, h: 40 });

    const moved = placeMarks(drawn, chassisId, [{ id: fan!.id, x: 280.4, y: 3 }]);
    expect(byShape(moved, 'fan')).toMatchObject({ x: 280, y: 3 });
    const named = setMarkText(moved, chassisId, bay!.id, '  ');
    expect(byShape(named, 'psu_bay')!.text).toBeNull();
    const gone = removeMarks(named, chassisId, [fan!.id]);
    expect(marksOf(gone, chassisId).map((m) => m.shape)).toEqual(['psu_bay']);
    expect(edgesIn(gone, fan!.id, 'HasMark')).toEqual([]);
  });

  it('refuses a polyline with too many corners and a mark on another box', () => {
    const a = box();
    const b = addFreeBoxDoc(a.doc, null, 300, 0, undefined);
    const points = Array.from({ length: 65 }, (_, i) => ({ x: i, y: i }));
    expect(() => addMarks(a.doc, a.chassisId, [{ face: 'front', shape: 'polyline', x: 0, y: 0, points }])).toThrow();
    const withMark = addMarks(b.doc, a.chassisId, [{ face: 'front', shape: 'light', x: 5, y: 5 }]);
    const [m] = marksOf(withMark, a.chassisId);
    expect(() => removeMarks(withMark, b.chassisId, [m!.id])).toThrow();
  });

  it('sizes a free-standing face by its outline and rack gear by its U', () => {
    expect(faceSizeMm('rack', 2, 'front', [])).toEqual({ w: 482.6, h: 88.9 });
    expect(faceSizeMm('free', 1, 'front', [])).toEqual({ w: 210, h: 450 });
    const outline = [{ face: 'front' as const, shape: 'rounded' as const, x: 0, y: 0, w: 220, h: 460, points: [] }];
    expect(faceSizeMm('free', 1, 'front', outline)).toEqual({ w: 220, h: 460 });
    expect(faceSizeMm('free', 1, 'rear', outline)).toEqual({ w: 210, h: 450 });
  });
});

describe('a drawing as the catalogue keeps it', () => {
  it('captures ports in millimetres and marks, and puts them on an empty box the same', () => {
    const src = box(2);
    const withFan = addMarks(src.doc, src.chassisId, [{ face: 'front', shape: 'fan', x: 400, y: 2 }]);
    const d = captureDrawing(withFan, src.chassisId, RACK, { name: 'DEC740 (ours)', cite: '  ' });
    expect(d).toMatchObject({ name: 'DEC740 (ours)', kind: 'rack', height_u: 1 });
    expect(d.cite).toBeUndefined();
    expect(d.faces.front!.ports.map((p) => p.label)).toEqual(['igc0', 'igc1']);
    expect(d.faces.front!.marks).toEqual([{ shape: 'fan', x_mm: 400, y_mm: 2 }]);

    const dst = addFreeBoxDoc(withFan, null, 600, 0, undefined);
    const placed = applyDrawing(dst.doc, dst.chassisId, d, { id: '01HF7YAT000000000000000001', version: 1 });
    expect(placed.batches.length).toBe(dst.doc.batches.length + 1);
    expect(drawnModelOf(findNode(placed, dst.chassisId))).toEqual({ id: '01HF7YAT000000000000000001', version: 1 });
    expect(captureDrawing(placed, dst.chassisId, RACK, { name: 'DEC740 (ours)' }).faces).toEqual(d.faces);
  });

  it('keeps a moved port and its cable, adds a new one, and stops on one the drawing removes', () => {
    const src = box(3);
    const ref = { id: '01HF7YAT000000000000000001', version: 1 };
    const v1 = captureDrawing(src.doc, src.chassisId, RACK, { name: 'fw' });
    let doc = applyDrawing(src.doc, src.chassisId, v1, ref);
    const igc0 = portByLabel(doc, src.chassisId, 'igc0')!;
    doc = connectOneEnd(doc, igc0.id);
    const igc2 = portByLabel(doc, src.chassisId, 'igc2')!;
    doc = connectOneEnd(doc, igc2.id);

    const v2: Drawing = structuredClone(v1);
    const front = v2.faces.front!;
    front.ports[0] = { ...front.ports[0]!, x_mm: front.ports[0]!.x_mm + 30 };
    front.ports.splice(2, 1);
    front.ports.push({ label: 'usb', connector: 'usb', x_mm: 300, y_mm: 20 });

    const plan = planUpdate(doc, src.chassisId, v2);
    expect(plan.moved).toEqual(['igc0']);
    expect(plan.added).toEqual(['usb']);
    expect(plan.removed).toEqual([{ portId: igc2.id, label: 'igc2', face: 'front', cabled: true }]);

    // Nothing changes until the person chooses.
    expect(() => applyDrawing(doc, src.chassisId, v2, { ...ref, version: 2 })).toThrow(UpdateNeedsChoiceError);

    const kept = applyDrawing(doc, src.chassisId, v2, { ...ref, version: 2 }, false);
    expect(portByLabel(kept, src.chassisId, 'igc2')).toBeDefined();
    expect(edgesIn(kept, igc0.id, 'Terminates').length).toBe(1);
    expect(portByLabel(kept, src.chassisId, 'igc0')!.id).toBe(igc0.id);
    expect(portByLabel(kept, src.chassisId, 'usb')).toBeDefined();
    expect(drawnModelOf(findNode(kept, src.chassisId))!.version).toBe(2);

    const removed = applyDrawing(doc, src.chassisId, v2, { ...ref, version: 2 }, true);
    expect(portByLabel(removed, src.chassisId, 'igc2')).toBeUndefined();
    expect(edgesIn(removed, igc2.id, 'Terminates')).toEqual([]);
  });
});
