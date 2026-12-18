import { describe, expect, it } from 'vitest';

import { addDoc } from '../../document/docs';
import { TYPED_AS_WRITTEN, addStep, callOff, createPlan, markDone, startPlan } from '../../document/plans';
import { setWorkField } from '../../document/work';
import { edgesIn, type Document } from '../../document/model';
import { docsRows } from './docsRows';
import { allColumns, FACETS, KINDS, kindNoun, type InvRow } from './kinds';
import { maintenanceRows } from './planRows';
import { buildPlaceIndex, inWhere } from './placeIndex';
import { filterRows, schemaFor } from './rowQuery';
import { placesFinder } from './thingPlaces';
import { smallEstate, T0 } from './testFixture';

const ACTOR = '01ARZ3NDEKTSV4RRFFQ69G5FAV';
const SOMEONE = '01BX5ZZKBKACTAV9WEVGEMMVRZ';
const at = { now: T0 + 60_000, actor: ACTOR };
const gate = TYPED_AS_WRITTEN;

function filter(kind: 'docs' | 'maintenance', rows: InvRow[], q: string): string[] {
  const schema = schemaFor(kindNoun(kind), allColumns(kind, []), FACETS[kind] ?? []);
  const out = filterRows(rows, schema, q);
  expect(out.parsed.errors).toEqual([]);
  return out.rows.map((r) => r.title);
}

function estateWithWork(): { doc: Document; placesOf: ReturnType<typeof placesFinder>; deviceOf: (name: string) => string } {
  const e = smallEstate();
  let doc = e.doc;
  const deviceOf = (name: string) => edgesIn(doc, e.chassis[name]!, 'HasChassis')[0]!.from;
  const idx = buildPlaceIndex(doc, e.view);
  doc = addDoc(doc, { kind: 'thing', id: deviceOf('lon1-a03-tor1') }, { title: 'How the A03 switch is wired', body: 'Uplinks on 0/0/0.', how: 'typed' }, { now: T0 + 1_000 }).doc;
  doc = addDoc(doc, { kind: 'thing', id: e.rackIds.B01! }, { title: 'B01 power', body: 'Two feeds.', how: 'typed' }, { now: T0 + 2_000 }).doc;
  doc = addDoc(doc, { kind: 'thing', id: e.cables['C-10500']! }, { title: 'Long run to core', body: '38 m.', how: 'typed' }, { now: T0 + 3_000 }).doc;
  doc = addDoc(doc, { kind: 'design' }, { title: 'Why it is built this way', body: '.', how: 'typed' }, { now: T0 + 4_000 }).doc;
  doc = addDoc(doc, { kind: 'model', model: 'EX4300' }, { title: 'EX4300 notes', body: '.', how: 'typed' }, { now: T0 + 5_000 }).doc;
  return { doc, placesOf: placesFinder(doc, idx), deviceOf };
}

describe('the Docs and Maintenance kinds (#375)', () => {
  it('are listed with the Issues, in the third group, and read as docs and plans', () => {
    expect(KINDS.map((k) => k.key)).toEqual(expect.arrayContaining(['docs', 'maintenance']));
    expect(kindNoun('docs', 1)).toBe('doc');
    expect(kindNoun('maintenance', 1)).toBe('plan');
    expect(kindNoun('maintenance', 3)).toBe('plans');
    // No tags or custom fields: a doc and a plan carry none.
    expect(allColumns('docs', []).map((c) => c.key)).not.toContain('tags');
    expect(allColumns('maintenance', []).map((c) => c.key)).not.toContain('tags');
  });
});

describe('Docs rows', () => {
  const { doc, placesOf } = estateWithWork();
  const rows = docsRows(doc, placesOf);
  const row = (title: string) => rows.find((r) => r.title === title)!;

  it('one row per doc, newest change first, saying what it is about', () => {
    expect(rows.map((r) => r.title)).toEqual(['EX4300 notes', 'Why it is built this way', 'Long run to core', 'B01 power', 'How the A03 switch is wired']);
    expect(row('How the A03 switch is wired').cells).toMatchObject({ about: 'lon1-a03-tor1', on: 'device', files: '' });
    expect(row('B01 power').cells.on).toBe('rack');
    expect(row('Long run to core').cells.on).toBe('cable');
    expect(row('Why it is built this way').cells).toMatchObject({ about: 'The design', on: 'design' });
    expect(row('EX4300 notes').cells).toMatchObject({ about: 'Model EX4300', on: 'model' });
  });

  it('stands where its thing stands; a design or model doc stands everywhere', () => {
    const inRack = (rack: string) => rows.filter((r) => inWhere(r.places, { site: '', row: '', rack })).map((r) => r.title);
    expect(inRack('A03')).toEqual(['EX4300 notes', 'Why it is built this way', 'How the A03 switch is wired']);
    // A cable stands at both ends: A04 and B01.
    expect(inRack('B01')).toEqual(['EX4300 notes', 'Why it is built this way', 'Long run to core', 'B01 power']);
    expect(inRack('A04')).toContain('Long run to core');
  });

  it('filters by what it is on, by place and by date changed', () => {
    expect(filter('docs', rows, 'on:rack')).toEqual(['B01 power']);
    expect(filter('docs', rows, 'rack:A03')).toEqual(['How the A03 switch is wired']);
    expect(filter('docs', rows, 'changed>2000-01-01')).toHaveLength(5);
    expect(filter('docs', rows, 'changed<2000-01-01')).toEqual([]);
  });
});

describe('Maintenance rows', () => {
  const e = smallEstate();
  let doc = e.doc;
  const idx = buildPlaceIndex(doc, e.view);
  const tor = edgesIn(doc, e.chassis['lon1-a03-tor1']!, 'HasChassis')[0]!.from;
  // Planned for December, on the A03 switch, two steps, one done, assigned.
  const dec = createPlan(doc, { title: 'Upgrade the A03 switch', windowStart: '2026-12-05T22:00', windowEnd: '2026-12-06T02:00', gate, ...at });
  doc = dec.doc;
  const s1 = addStep(doc, dec.id, { kind: 'other', change: 'Drain', targets: [tor], gate, ...at });
  doc = s1.doc;
  doc = addStep(doc, dec.id, { kind: 'other', change: 'Upgrade', targets: [tor], gate, ...at }).doc;
  doc = startPlan(doc, dec.id, at);
  doc = markDone(doc, s1.id, { check: () => null, ...at });
  doc = setWorkField(doc, dec.id, 'assigned_to', SOMEONE, { gate, ...at });
  // Planned for November, on a port in B01.
  const nov = createPlan(doc, { title: 'Re-patch the firewall', windowStart: '2026-11-20T21:00', gate, ...at });
  doc = nov.doc;
  doc = addStep(doc, nov.id, { kind: 'other', change: 'Move', targets: [e.ports['lon1-b01-fw1']![0]!], gate, ...at }).doc;
  // Called off, December, no steps.
  const off = createPlan(doc, { title: 'Old idea', windowStart: '2026-12-10T21:00', gate, ...at });
  doc = callOff(off.doc, off.id, { reason: 'not_needed', gate, ...at });

  const placesOf = placesFinder(doc, idx);
  const rows = maintenanceRows(doc, { placesOf, people: { [SOMEONE]: 'Sam Rivera' }, clashes: new Map([[dec.id, 2]]) });
  const row = (title: string) => rows.find((r) => r.title === title)!;

  it('says the state, window, steps done of all, who and how many plans it meets', () => {
    expect(row('Upgrade the A03 switch').cells).toMatchObject({ state: 'Doing', steps: '1 of 2', assigned: 'Sam Rivera', clashes: '2' });
    expect(row('Upgrade the A03 switch').cells.window).toMatch(/5 Dec/);
    expect(row('Re-patch the firewall').cells).toMatchObject({ state: 'Planned', steps: '0 of 1', assigned: '', clashes: '' });
    expect(row('Old idea').cells).toMatchObject({ state: 'Called off', steps: 'No steps', clashes: 'None' });
  });

  it('`state:open window>2026-12-01` keeps the plans still to run from December', () => {
    expect(filter('maintenance', rows, 'state:open window>2026-12-01')).toEqual(['Upgrade the A03 switch']);
    expect(filter('maintenance', rows, 'state:open')).toEqual(expect.arrayContaining(['Upgrade the A03 switch', 'Re-patch the firewall']));
    expect(filter('maintenance', rows, 'state:over')).toEqual(['Old idea']);
    expect(filter('maintenance', rows, 'state:"called off"')).toEqual(['Old idea']);
  });

  it('stands where the things it touches stand; a plan touching nothing stands everywhere', () => {
    const inRack = (rack: string) => rows.filter((r) => inWhere(r.places, { site: '', row: '', rack })).map((r) => r.title);
    expect(inRack('A03')).toEqual(expect.arrayContaining(['Upgrade the A03 switch', 'Old idea']));
    expect(inRack('A03')).not.toContain('Re-patch the firewall');
    expect(inRack('B01')).toEqual(expect.arrayContaining(['Re-patch the firewall', 'Old idea']));
  });

  it('a name the server has not given yet stays blank; one it does not know says so', () => {
    const blank = maintenanceRows(doc, { placesOf, people: null, clashes: null });
    expect(blank.find((r) => r.title === 'Upgrade the A03 switch')!.cells.assigned).toBe('');
    const gone = maintenanceRows(doc, { placesOf, people: {}, clashes: null });
    expect(gone.find((r) => r.title === 'Upgrade the A03 switch')!.cells.assigned).toBe('Someone without Draw here');
  });
});
