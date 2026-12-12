// The face editor's first draw (d62): the faces offered, the ruler, the palette's drawn glyphs, the
// panel's words, and the newer-drawing banner. Pointer work is driven in the real app.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import { addFreeBoxDoc } from '../../racks/freeActions';
import { addSketchPortRange } from '../../../document/commands';
import { addMarks, planUpdate, type Drawing } from '../../../document/faceMarks';
import { emptyDocument } from '../../../document/model';
import { viewOf, type ChassisView } from '../../../document/view';
import { FaceEditor } from './FaceEditor';
import type { FacePanelModel } from './FacePanel';
import { FacePanel } from './FacePanel';
import { portRects } from './faceItems';
import { ModelBanner } from './ModelBanner';

function freeBox(): { chassis: ChassisView; doc: ReturnType<typeof emptyDocument>; id: string } {
  const made = addFreeBoxDoc(emptyDocument(), null, 0, 0, undefined);
  let doc = addSketchPortRange(made.doc, made.chassisId, { labelPrefix: 'xe', first: 0, last: 3, connector: 'sfp_plus', face: 'front' });
  doc = addMarks(doc, made.chassisId, [{ face: 'rear', shape: 'psu_bay', x: 10, y: 10, w: 50, h: 40 }]);
  const chassis = viewOf(doc, []).unplaced.find((c) => c.id === made.chassisId)!;
  return { chassis, doc, id: made.chassisId };
}

const model: FacePanelModel = { available: true, loaded: true, error: null, current: null, canSign: false, onSave: async () => '', onSign: async () => {}, choices: [], onUse: () => null };
const noop = () => {};

describe('the face editor, first drawn', () => {
  it('offers every face of a free-standing box, and only front and rear for rack gear', () => {
    const { chassis } = freeBox();
    const props = { chassis, onEdit: () => true, onSetText: noop, onUndo: noop, onRedo: noop, onDone: noop, model };
    const free = renderToStaticMarkup(createElement(FaceEditor, props));
    expect(free).toContain('data-testid="face-editor"');
    expect(free).not.toContain('rack gear has no sides');
    expect(free.match(/<button[^>]*disabled=""[^>]*>(Left|Right)</g)).toBeNull();

    const rack = renderToStaticMarkup(createElement(FaceEditor, { ...props, chassis: { ...chassis, heightU: 1, placement: { kind: 'rack', rackId: 'r', uStart: 1 } as unknown as ChassisView['placement'] } }));
    expect(rack).toContain('rack gear has no sides');
    expect(rack).toMatch(/disabled="">Left</);
    expect(rack).toContain('482.6 mm');
    expect(rack).toContain('Full · 482.6 mm');
  });

  it('draws the palette with glyphs, never emoji', () => {
    const { chassis } = freeBox();
    const html = renderToStaticMarkup(createElement(FaceEditor, { chassis, onEdit: () => true, onSetText: noop, onUndo: noop, onRedo: noop, onDone: noop, model }));
    for (const word of ['RJ45', 'SFP+', 'QSFP28', 'USB', 'Console', 'Power C14', 'PSU bay', 'Card slot', 'Drive bay', 'Status light', 'Fan grille', 'Label', 'Rectangle', 'Rounded', 'Line', 'Polyline']) expect(html).toContain(`<span>${word}</span>`);
    expect(html).not.toMatch(/\p{Extended_Pictographic}/u);
  });

  it('names a group of ports and offers the presets; lists each face', () => {
    const { chassis } = freeBox();
    const ports = portRects(chassis, 'front');
    const html = renderToStaticMarkup(
      createElement(FacePanel, { chassis, face: 'front', kind: 'free', size: { w: 210, h: 450 }, selectedIds: new Set(ports.map((p) => p.id)), ports, marks: [], onLayOut: noop, onSetText: noop, onPlaceMark: noop, model }),
    );
    expect(html).toContain('4 × SFP+ · xe0 – xe3');
    expect(html).toContain('two rows, odd on top');
    expect(html).toContain('4 SFP+');
    expect(html).toContain('1 PSU bay');
  });
});

describe('the newer-drawing banner', () => {
  it('names the versions and offers this box, all, and what changes', () => {
    const { doc, id } = freeBox();
    const drawing: Drawing = { name: 'Edge 4', kind: 'free', faces: { front: { ports: [{ label: 'xe0', connector: 'sfp_plus', x_mm: 20, y_mm: 20 }], marks: [] } } };
    const plan = planUpdate(doc, id, drawing);
    const html = renderToStaticMarkup(
      createElement(ModelBanner, { u: { host: 'fw-01', name: 'Edge 4', from: 1, to: 2, savedAt: 1_765_000_000, others: 2, plan, removedAll: plan.removed, onUpdate: noop } }),
    );
    expect(html).toContain('fw-01’s model has a newer drawing.');
    expect(html).toContain('Edge 4 version 2');
    expect(html).toContain('version 1, until you say so');
    expect(html).toContain('Update this box');
    expect(html).toContain('Update all 3 boxes');
    expect(html).toContain('See what changes');
    expect(plan.removed.map((r) => r.label).sort()).toEqual(['xe1', 'xe2', 'xe3']);
  });
});
