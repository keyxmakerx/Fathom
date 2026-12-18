import { describe, expect, it } from 'vitest';

import { connectPorts } from '../../document/cables';
import { addSketchPort, createRack, createShelf, createSketchDevice, createSurface, fixTo, movePlacement, placeOnShelf, resizeShelf } from '../../document/commands';
import { parseNodeId, type Document, type NodeKind } from '../../document/model';
import { emptyDocument } from '../../document/model';
import { viewOf, type ClosetView } from '../../document/view';
import { createPremises } from '../../document/emptyDesign';
import { benchSummary, bringInRows, pullOut, pushBack } from './benchItems';
import { benchCables, benchLayout, benchPlates, portAt, portsFacing, U_COL } from './benchLayout';

const ME = 'account:tester';

function newest(before: Document, after: Document, kind: NodeKind): string {
  const had = new Set(before.nodes.map((n) => n.id));
  return after.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === kind)!.id;
}

function sketch(doc: Document, hostname: string, ports: [string, string, 'front' | 'rear' | 'left'][]): { doc: Document; id: string } {
  let d = createSketchDevice(doc, { hostname, actor: ME });
  const id = newest(doc, d, 'Chassis');
  for (const [label, connector, face] of ports) d = addSketchPort(d, id, { label, connector, face }, { actor: ME });
  return { doc: d, id };
}

/** A 12U rack with a switch at U9 and a shelf of one NUC at U2, a wall with an ONT, and a spare box nowhere. */
function scene(): { view: () => ClosetView; doc: Document; ids: Record<string, string> } {
  const p = createPremises(emptyDocument(), { actor: ME });
  let doc = createRack(p.doc, p.premisesId, { label: 'R1', heightU: 12, unitNumbering: 'ascending', actor: ME });
  const rackId = newest(p.doc, doc, 'Rack');
  const sw = sketch(doc, 'sw-core', [['1', 'rj45', 'front'], ['2', 'rj45', 'front'], ['PSU', 'c14', 'rear']]);
  doc = movePlacement(sw.doc, sw.id, { kind: 'rack', rackId, positionU: 9, face: 'front' }, { actor: ME });
  const before = doc;
  doc = createShelf(doc, rackId, { positionU: 2, label: 'Shelf A', actor: ME });
  const shelfId = newest(before, doc, 'PassiveNode');
  doc = resizeShelf(doc, shelfId, { slots: 2 }, { actor: ME, catalogue: [] });
  const nuc = sketch(doc, 'nuc-01', [['eth0', 'rj45', 'front'], ['DC', 'c14', 'rear']]);
  doc = placeOnShelf(nuc.doc, nuc.id, shelfId, 1, { actor: ME });
  const wallDoc = createSurface(doc, p.premisesId, { label: 'Study wall', form: 'wall', actor: ME });
  const wallId = newest(doc, wallDoc, 'Surface');
  const ont = sketch(wallDoc, 'ont-01', [['eth0', 'rj45', 'front'], ['reset', 'other', 'left']]);
  doc = fixTo(ont.doc, ont.id, wallId, { xMm: 100, yMm: 100 }, { actor: ME });
  const spare = sketch(doc, 'switch-8', [['1', 'rj45', 'front'], ['2', 'rj45', 'front']]);
  doc = spare.doc;
  const ids = { rackId, shelfId, wallId, sw: sw.id, nuc: nuc.id, ont: ont.id, spare: spare.id };
  return { doc, ids, view: () => viewOf(doc, []) };
}

describe('pulling out and pushing back', () => {
  it('a rack comes whole, with what sits on its shelves as boxes of their own', () => {
    const { view, ids } = scene();
    const items = pullOut(view(), [{ kind: 'rack', id: ids.rackId }]);
    expect(items).toEqual([{ kind: 'rack', id: ids.rackId }, { kind: 'chassis', id: ids.nuc }]);
    expect(benchSummary(view(), items)).toBe('R1 and 1 box pulled out');
  });

  it('a shelf or a wall comes as the boxes on it; nothing is listed twice', () => {
    const { view, ids } = scene();
    const items = pullOut(view(), [{ kind: 'shelf', id: ids.shelfId }, { kind: 'surface', id: ids.wallId }, { kind: 'chassis', id: ids.nuc }]);
    expect(items).toEqual([{ kind: 'chassis', id: ids.nuc }, { kind: 'chassis', id: ids.ont }]);
  });

  it('pushing a rack back takes the boxes from its shelves with it, and leaves the rest', () => {
    const { view, ids } = scene();
    const items = pullOut(view(), [{ kind: 'rack', id: ids.rackId }, { kind: 'chassis', id: ids.ont }]);
    expect(pushBack(view(), items, `rack:${ids.rackId}`)).toEqual([{ kind: 'chassis', id: ids.ont }]);
    expect(pushBack(view(), items, `chassis:${ids.ont}`)).toEqual([{ kind: 'rack', id: ids.rackId }, { kind: 'chassis', id: ids.nuc }]);
  });

  it('nothing on the bench is written to the design', () => {
    const { view, doc, ids } = scene();
    const before = JSON.stringify(doc);
    const v = view();
    benchLayout(v, pullOut(v, [{ kind: 'rack', id: ids.rackId }]), 'rear', new Map([['rack:' + ids.rackId, { x: 500, y: 500 }]]), new Set([ids.sw]));
    expect(JSON.stringify(doc)).toBe(before);
  });
});

describe('the bench laid out', () => {
  it('draws a rack with its devices at their units and the shelf row naming what stands beside', () => {
    const { view, ids } = scene();
    const v = view();
    const bench = benchLayout(v, pullOut(v, [{ kind: 'rack', id: ids.rackId }]), 'front', new Map());
    const rack = bench.blocks.find((b) => b.rack)!.rack!;
    const plate = rack.plates.find((p) => p.chassis.id === ids.sw)!;
    expect(plate.x - rack.x).toBe(U_COL);
    expect(plate.y - rack.y).toBe((12 - 9) * 16);
    expect(rack.rows.find((r) => r.kind === 'shelf')!.text).toBe('Shelf A · nuc-01 beside');
    expect(bench.blocks.some((b) => b.plate?.chassis.id === ids.nuc && b.plate.lives === 'Shelf A, slot 1')).toBe(true);
  });

  it('turned round, the frame mirrors: plates to the left, U numbers on the right', () => {
    const { view, ids } = scene();
    const v = view();
    const rack = benchLayout(v, [{ kind: 'rack', id: ids.rackId }], 'rear', new Map()).blocks[0]!.rack!;
    expect(rack.plates[0]!.x - rack.x).toBe(0);
  });

  it('a device pulled beside its rack leaves a marked gap and stands on its own', () => {
    const { view, ids } = scene();
    const v = view();
    const bench = benchLayout(v, [{ kind: 'rack', id: ids.rackId }], 'front', new Map([[`chassis:${ids.sw}`, { x: 900, y: 40 }]]), new Set([ids.sw]));
    const rack = bench.blocks[0]!.rack!;
    expect(rack.plates.some((p) => p.chassis.id === ids.sw)).toBe(false);
    expect(rack.rows.find((r) => r.kind === 'out')!.text).toBe('sw-core · out beside the rack');
    const loose = bench.blocks.find((b) => b.plate?.chassis.id === ids.sw)!.plate!;
    expect([loose.x, loose.y]).toEqual([900, 40]);
  });

  it('on a phone the loose plates go under the racks', () => {
    const { view, ids } = scene();
    const v = view();
    const bench = benchLayout(v, pullOut(v, [{ kind: 'rack', id: ids.rackId }]), 'front', new Map(), new Set(), true);
    const nuc = bench.blocks.find((b) => b.plate)!.plate!;
    expect(nuc.x).toBe(0);
    expect(nuc.y).toBeGreaterThan(12 * 16);
  });

  it('drops an item a colleague removed', () => {
    const { view } = scene();
    expect(benchLayout(view(), [{ kind: 'chassis', id: 'chassis:gone' }], 'front', new Map()).items).toEqual([]);
  });
});

describe('turn round', () => {
  it('a racked device shows the face that looks that way, with its inlets', () => {
    const { view, ids } = scene();
    const sw = view().racks[0]!.chassis.find((c) => c.id === ids.sw)!;
    expect(portsFacing(sw, 'front', false).map((p) => p.label)).toEqual(['1', '2']);
    expect(portsFacing(sw, 'rear', false).map((p) => p.label)).toEqual(['PSU']);
  });

  it('a free-standing box shows its rear and both sides turned round', () => {
    const { view, ids } = scene();
    const ont = view().surfaces[0]!.fixtures.find((f) => f.id === ids.ont)!.chassis!;
    expect(portsFacing(ont, 'front', true).map((p) => p.label)).toEqual(['eth0']);
    expect(portsFacing(ont, 'rear', true).map((p) => p.label)).toEqual(['reset']);
  });
});

describe('cables on the bench', () => {
  it('a cable to a box placed nowhere still draws, from port centre to port centre', () => {
    const s = scene();
    const v0 = s.view();
    const swPort = v0.racks[0]!.chassis.find((c) => c.id === s.ids.sw)!.ports[0]!.id;
    const sparePort = v0.unplaced.find((c) => c.id === s.ids.spare)!.ports[0]!.id;
    const v = viewOf(connectPorts(s.doc, swPort, sparePort, { sheath: 'blue' }, { actor: ME }), []);
    const bench = benchLayout(v, [{ kind: 'rack', id: s.ids.rackId }, { kind: 'chassis', id: s.ids.spare }], 'front', new Map());
    const plates = benchPlates(bench);
    const cables = benchCables(plates, v);
    expect(cables).toHaveLength(1);
    const a = portAt(plates.find((p) => p.chassis.id === s.ids.sw)!, swPort)!;
    const b = portAt(plates.find((p) => p.chassis.id === s.ids.spare)!, sparePort)!;
    expect([cables[0]!.a, cables[0]!.b]).toEqual([a, b]);
    // Turned round, the front ports are out of sight and so is the cable.
    expect(benchCables(benchPlates(benchLayout(v, bench.items, 'rear', new Map())), v)).toHaveLength(0);
  });
});

describe('Bring in…', () => {
  it('finds anything in the design by name, not what is already on the bench', () => {
    const { view, ids } = scene();
    const v = view();
    expect(bringInRows(v, 'switch', [])[0]!.item).toEqual({ kind: 'chassis', id: ids.spare });
    expect(bringInRows(v, 'study', []).map((r) => r.item.kind)).toContain('surface');
    const onBench = pullOut(v, [{ kind: 'rack', id: ids.rackId }]);
    const names = bringInRows(v, '', onBench).map((r) => r.name);
    expect(names).not.toContain('R1');
    expect(names).not.toContain('sw-core');
    expect(names).not.toContain('nuc-01');
    expect(names).toContain('switch-8');
  });
});
