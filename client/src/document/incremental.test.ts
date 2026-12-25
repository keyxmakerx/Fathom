// Editing without rebuilding the rest (#459): what an edit leaves alone is handed back as it was,
// and what it touched is built afresh, equal to a build from nothing.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

import { at, house } from './docFixture';
import { setDeviceField } from './edit';
import { addSketchPort, createSketchDevice } from './commands';
import { FIELDS_READ, deriveNetworks } from './networks-derive';
import { connectPorts } from './cables';
import { CABLE_STORE, keptCount, viewOf } from './view';
import { EDGE_KINDS, NODE_KINDS, edgesOut, nodesOfKind, isNodeOfKind } from './model';

const CATALOGUE: never[] = [];

describe('viewOf keeps what an edit did not touch', () => {
  it('hands back the same rack, cable and unplaced views, and an equal view to a fresh build', () => {
    const { doc, dock, sw } = house();
    const before = viewOf(doc, CATALOGUE);
    expect(viewOf(doc, CATALOGUE).racks[0]).toBe(before.racks[0]);

    // A rename of a device that stands in no rack: the rack and the cables are kept.
    const renamed = setDeviceField(doc, dock.id, 'hostname', 'dock-02', at());
    const after = viewOf(renamed, CATALOGUE);
    expect(after.racks[0]).toBe(before.racks[0]);
    for (const c of before.cables) expect(after.cables.find((x) => x.id === c.id)).toBeDefined();
    expect(JSON.parse(JSON.stringify(after))).toEqual(JSON.parse(JSON.stringify(viewOf(renamed, []))));

    // A rename inside the rack rebuilds that rack and shows the new name.
    const inRack = setDeviceField(renamed, sw.id, 'hostname', 'sw-core-2', at());
    const changed = viewOf(inRack, CATALOGUE);
    expect(changed.racks[0]).not.toBe(after.racks[0]);
    expect(changed.racks[0]!.chassis.map((c) => c.hostname)).toContain('sw-core-2');
    expect(JSON.parse(JSON.stringify(changed))).toEqual(JSON.parse(JSON.stringify(viewOf(inRack, []))));
  });

  it('rebuilds a cable when a port it ends on goes away or a new cable is drawn', () => {
    const { doc, sw, dock } = house();
    const before = viewOf(doc, CATALOGUE);
    const extra = addSketchPort(doc, dock.chassis, { label: 'eth1', connector: 'rj45', face: 'front' }, at());
    const port = edgesOut(extra, dock.chassis, 'HasPort').map((e) => e.to).find((p) => !Object.values(dock.ports).includes(p))!;
    const cabled = connectPorts(extra, sw.ports['Et2']!, port, {}, at());
    const after = viewOf(cabled, CATALOGUE);
    expect(after.cables.length).toBe(before.cables.length + 1);
    expect(JSON.parse(JSON.stringify(after))).toEqual(JSON.parse(JSON.stringify(viewOf(cabled, []))));
  });

  it('lets go of cables and racks that are gone, and of a design that is closed', () => {
    const { doc, dock } = house();
    const catalogue: never[] = [];
    viewOf(doc, catalogue);
    const cables = keptCount(CABLE_STORE);
    expect(cables).toBeGreaterThan(0);
    expect(keptCount(catalogue)).toBeGreaterThan(0);
    // The same cables, one fewer: the store follows.
    const gone = { ...doc, nodes: doc.nodes.map((n) => (n.id === viewOf(doc, catalogue).cables[0]!.id ? { ...n, absentSince: 1 } : n)) };
    viewOf(gone, catalogue);
    expect(keptCount(CABLE_STORE)).toBe(cables - 1);
    // Another design with no cables at all: nothing of the first is kept.
    viewOf(createSketchDevice({ ...doc, nodes: [], edges: [] }, { hostname: 'x', ...at() }), catalogue);
    expect(keptCount(CABLE_STORE)).toBe(0);
    void dock;
  });

  it('shows a box added with no rack', () => {
    const { doc } = house();
    viewOf(doc, CATALOGUE);
    const added = createSketchDevice(doc, { hostname: 'loose-box', ...at() });
    const after = viewOf(added, CATALOGUE);
    expect(after.unplaced.map((u) => u.hostname)).toContain('loose-box');
  });
});

describe('deriveNetworks keeps its answer across an edit it cannot change', () => {
  it('a rename keeps the answer, a role change derives again', () => {
    const { doc, dock, sw } = house();
    const first = deriveNetworks(doc);
    const renamed = setDeviceField(doc, dock.id, 'hostname', 'dock-02', at());
    expect(deriveNetworks(renamed)).toBe(first);
    const reRoled = setDeviceField(renamed, sw.id, 'role', 'switch', at());
    const derived = deriveNetworks(reRoled);
    expect(derived).not.toBe(first);
    expect(derived).toEqual(deriveNetworks({ ...reRoled }));
  });

  it('names every field the derivation reads', () => {
    const source = readFileSync(fileURLToPath(new URL('./networks-derive.ts', import.meta.url)), 'utf8');
    const body = source.slice(0, source.indexOf('// Keeping the answer across an edit'));
    // Every kind of quote, so a double-quoted or template literal cannot slip past.
    const named = new Set([...body.matchAll(/['"`]([A-Z][A-Za-z]+\.[a-z_]+)['"`]/g)].map((m) => m[1]!));
    expect(named.size).toBeGreaterThan(15);
    // A field key starts with a node or edge kind; a backticked `Type.member` in a comment does not.
    const kinds = new Set<string>([...NODE_KINDS, ...EDGE_KINDS]);
    expect([...named].filter((k) => kinds.has(k.split('.')[0]!) && !FIELDS_READ.has(k))).toEqual([]);
    // And every read names its field by a literal: a key built at run time is invisible to the list above.
    const reads = [...body.matchAll(/\b(fieldValue|numberField|asStringArrayField)\(\s*[^,()]+(?:\([^)]*\))?[^,()]*,\s*([^)]+)\)/g)];
    expect(reads.length).toBeGreaterThan(20);
    // (The two helpers' own signatures and their pass-through of `name` are the only calls that take a variable.)
    const variable = reads.filter((m) => !/^['"]/.test(m[2]!.trim()) && !/fields: Readonly|\(fields, name\)/.test(m[0]));
    expect(variable.map((m) => m[0])).toEqual([]);
    // Nothing indexes a node's fields by hand, either (the provenance walk in buildIndex is the one exception).
    expect([...body.matchAll(/\.fields\[/g)]).toHaveLength(0);
  });
});

describe('nodesOfKind', () => {
  it('lists exactly the nodes a scan by kind finds, in document order, and again from the same array', () => {
    const { doc } = house();
    for (const kind of ['Device', 'Chassis', 'PhysicalPort', 'Cable', 'Rack', 'Premises', 'Issue'] as const) {
      const scanned = doc.nodes.filter((n) => isNodeOfKind(n.id, kind));
      expect(nodesOfKind(doc, kind)).toEqual(scanned);
      expect(nodesOfKind(doc, kind)).toBe(nodesOfKind(doc, kind));
    }
    expect(nodesOfKind(doc, 'Device').length).toBeGreaterThan(0);
  });
});
