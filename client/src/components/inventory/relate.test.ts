import { describe, expect, it } from 'vitest';

import { deriveNetworks } from '../../document/networks-derive';
import { viewOfAll } from '../../document/view';
import { buildSample, sample } from '../home/sampleNetwork';
import { bulkEstate } from './bulkEstate';
import { FACETS, allColumns, cableRows, deviceRows, type InvRow } from './kinds';
import { buildPlaceIndex } from './placeIndex';
import { parseQuery } from './query';
import { buildRelateGraph, canvasKeys, filterRelated, groupKeys, runRelations } from './relate';
import { schemaFor } from './rowQuery';
import { readFilter, writeFilter } from './relateWords';

function setUp(doc: Parameters<typeof viewOfAll>[0]) {
  const view = viewOfAll(doc, []);
  const idx = buildPlaceIndex(doc, view);
  const devices = deviceRows(doc, view, [], idx);
  const g = buildRelateGraph({ view, idx, devices, networks: () => deriveNetworks(doc) });
  const schema = schemaFor('devices', allColumns('devices', []), FACETS.devices ?? []);
  const run = (q: string) => runRelations(g, idx, parseQuery(q, schema.fields, 'devices').terms, schema);
  const names = (q: string) => run(q).keys.map((k) => g.name(k));
  return { doc, view, idx, devices, g, schema, run, names };
}

describe('the home lab', () => {
  const lab = setUp(buildSample(sample('home-lab'), new Map()).doc);

  it('finds the switches with a drawn path to an address, with hops and how the path runs', () => {
    const r = lab.run('path-to:192.168.30.21 role:switch');
    expect(r.errors).toEqual([]);
    const byName = new Map(r.keys.map((k) => [lab.g.name(k), r.hits.get(k)!]));
    expect([...byName.keys()].sort()).toEqual(['switch-1', 'switch-2']);
    expect(byName.get('switch-1')!.hops).toBe(1);
    expect(byName.get('switch-1')!.how).toBe('8 → camera-1');
    expect(byName.get('switch-2')!.hops).toBe(2);
    expect(byName.get('switch-2')!.how).toBe('1 → switch-1 → camera-1');
  });

  it('never says a flow is permitted, denied or reachable', () => {
    const r = lab.run('path-to:camera-1');
    for (const h of r.hits.values()) expect(h.how).not.toMatch(/permit|denied|allowed|blocked|reach/i);
  });

  it('chains with those, and narrows with a second thing', () => {
    expect(lab.names('path-to:desktop-1 role:switch cabled-to:those role:server').sort()).toEqual(['nas-1', 'pi-1', 'server-1']);
    expect(lab.names('cabled-to:switch-1 same-rack:router-1').sort()).toEqual(['nas-1', 'pi-1', 'server-1']);
  });

  it('answers networks, VLANs and racks', () => {
    expect(lab.names('member-of:vlan:30').sort()).toEqual(['camera-1', 'camera-2', 'router-1', 'switch-1']);
    expect(lab.names('same-network:camera-1 -role:switch').sort()).toEqual(['camera-2', 'router-1']);
    expect(lab.names('same-rack:switch-1').sort()).toEqual(['nas-1', 'pi-1', 'router-1', 'server-1']);
  });

  it('names what it cannot answer, and keeps the rest of the line', () => {
    expect(lab.run('cabled-to:nobody').errors[0]!.message).toMatch(/no device is named “nobody”/);
    expect(lab.run('cabled-to:those').errors[0]!.message).toMatch(/results so far/);
    expect(lab.run('member-of:switch-1').errors[0]!.message).toMatch(/VLAN or a tag/);
    const negated = parseQuery('-path-to:switch-1', lab.schema.fields);
    expect(negated.errors[0]!.message).toMatch(/minus/);
    const bracketed = parseQuery('(path-to:switch-1 | role:server)', lab.schema.fields);
    expect(bracketed.errors[0]!.message).toMatch(/brackets/);
  });

  it('groups by rack, type and VLAN, a device under each of its values', () => {
    const r = lab.run('path-to:camera-1');
    expect(groupKeys(lab.g, lab.idx, r.keys, 'rack').map((x) => x.label)).toEqual(['Rack 1', 'No rack']);
    expect(groupKeys(lab.g, lab.idx, r.keys, 'type').map((x) => x.label)).toContain('switch');
    const vlans = groupKeys(lab.g, lab.idx, r.keys, 'vlan');
    expect(vlans.find((x) => x.label === 'VLAN 30 · cameras')!.keys.map((k) => lab.g.name(k)).sort()).toEqual(['camera-2', 'router-1', 'switch-1']);
  });

  it('lights the results, the start and the cables between for Show on canvas', () => {
    const r = lab.run('path-to:camera-1 role:switch');
    const keys = canvasKeys(lab.g, r);
    const id = (name: string) => lab.devices.find((d) => d.title === name)!.deviceNodeId!;
    expect(keys.has(id('switch-2'))).toBe(true);
    expect(keys.has(id('camera-1'))).toBe(true);
    expect(keys.has(id('nas-1'))).toBe(false);
    expect([...keys].some((k) => k.startsWith('cable:'))).toBe(true);
  });

  it('narrows the Cables list to the runs that touch the result', () => {
    const { doc, view, idx } = lab;
    const rows: InvRow[] = cableRows(doc, view, idx);
    const schema = schemaFor('cables', allColumns('cables', []), FACETS.cables ?? []);
    const out = filterRelated(rows, schema, 'cabled-to:switch-2', 'cables', () => lab.g, idx);
    expect(out.parsed.errors).toEqual([]);
    // switch-2's three neighbours each have a cable to it, and switch-1 has cables to others too.
    expect(out.rows.length).toBeGreaterThan(3);
    expect(out.rows.length).toBeLessThan(rows.length);
    const models = filterRelated(rows, schema, 'cabled-to:switch-2', 'models', () => lab.g, idx);
    expect(models.parsed.errors[0]!.message).toMatch(/Devices, Ports, Cables and Racks/);
  });
});

describe('a design with patch panels', () => {
  const big = bulkEstate({ scale: 0.05 });
  const e = setUp(big.doc);

  it('crosses a patch panel as one hop and never lists a passive panel, as a switch or at all', () => {
    const r = e.run(`path-to:${big.known.torDevice} role:switch`);
    expect(r.keys.length).toBeGreaterThan(0);
    for (const k of r.keys) expect(e.g.rows.get(k)!.cells.role).toBe('switch');
    const all = e.run(`path-to:${big.known.torDevice}`);
    const passive = new Set(e.view.racks.flatMap((rk) => rk.shelves.flatMap((s) => s.occupants.filter((o) => o.kind === 'passive').map((o) => o.id))));
    for (const k of all.keys) expect(passive.has(e.g.rows.get(k)!.selection!.id)).toBe(false);
    const core = all.keys.find((k) => /-core[12]$/.test(e.g.name(k)));
    expect(core).toBeDefined();
    expect(all.hits.get(core!)!.hops).toBe(1);
  });
});

describe('the words both ways', () => {
  const lines = [
    'path-to:10.0.20.15 role:switch group:rack',
    'path-to:vlan:20 cabled-to:those (role:switch | role:router) -name~lab group:vlan',
    'member-of:tag:edge same-rack:"core 1" model~R7',
    'same-network:device:vlan:9',
    'role:server',
  ];
  it.each(lines)('round-trips %s through the step builder', (line) => {
    expect(writeFilter(readFilter(line))).toBe(line);
  });

  it('reads the start, the steps and the grouping', () => {
    const f = readFilter('path-to:10.0.20.15 role:switch group:rack');
    expect(f.group).toBe('rack');
    expect(f.steps).toEqual([
      { type: 'relation', relation: 'path-to', anchor: { kind: 'address', value: '10.0.20.15' } },
      { type: 'condition', unit: 'role:switch' },
    ]);
  });
});

describe('a long drawn chain', () => {
  // d0 - d1 - ... - d(N-1), each cabled to the next: routes are built from their parent's, one step per device.
  const N = 3000;
  const key = (i: number) => `d${i}`;
  const rows = new Map(Array.from({ length: N }, (_, i) => [key(i), { key: key(i), title: key(i), cells: {}, tags: [], ids: {} } as unknown as InvRow]));
  const g = {
    rows,
    name: (k: string) => k,
    keyOfHost: new Map<string, string>(),
    keyOfDevice: new Map<string, string>(),
    links: (k: string) => {
      const i = Number(k.slice(1));
      const out = [];
      if (i > 0) out.push({ to: key(i - 1), port: 'a', farPort: 'b', cables: [`c${i - 1}`] });
      if (i < N - 1) out.push({ to: key(i + 1), port: 'b', farPort: 'a', cables: [`c${i}`] });
      return out;
    },
    runEnds: () => [],
    vendorOf: () => '',
    networks: () => {
      throw new Error('not used');
    },
  } as Parameters<typeof runRelations>[0];
  const idx = setUp(buildSample(sample('home-lab'), new Map()).doc).idx; // not read by path-to
  const run = () => runRelations(g, idx, parseQuery('path-to:device:d0', [], 'devices').terms, null);

  it('names the nearest step, then … then the start, and lights the whole route once', () => {
    const r = run();
    expect(r.errors).toEqual([]);
    expect(r.keys.length).toBe(N - 1);
    expect(r.hits.get(key(2))!.how).toBe('a → d1 → d0');
    expect(r.hits.get(key(N - 1))!.hops).toBe(N - 1);
    expect(r.hits.get(key(N - 1))!.how).toBe(`a → d${N - 2} → … → d0`);
    const lit = canvasKeys(g, { ...r, keys: [key(N - 1)] });
    expect(lit.size).toBe(N - 1); // every cable from d(N-1) back to d0; these rows carry no canvas ids
  });
});
