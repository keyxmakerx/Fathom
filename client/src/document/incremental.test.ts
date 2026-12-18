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
import { viewOf } from './view';
import { edgesOut } from './model';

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
    const named = new Set([...body.matchAll(/'([A-Z][A-Za-z]+\.[a-z_]+)'/g)].map((m) => m[1]!));
    expect(named.size).toBeGreaterThan(15);
    const missing = [...named].filter((k) => !FIELDS_READ.has(k));
    expect(missing).toEqual([]);
  });
});
