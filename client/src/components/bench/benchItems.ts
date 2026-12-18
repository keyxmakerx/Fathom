// ADR-0102: what goes onto the bench and comes off it, and Bring in…'s search. Pure.

import { rackDevices, type ClosetView, type FixtureView } from '../../document/view';
import { findDevice, findRack, findShelf } from '../drawing/lookup';
import { livesAt, type BenchItem } from './benchLayout';

function fixtureIds(fixtures: readonly FixtureView[], out: BenchItem[]): void {
  for (const f of fixtures) {
    if (f.chassis) out.push({ kind: 'chassis', id: f.chassis.id });
    fixtureIds(f.fixtures, out);
  }
}

/** What pulling `targets` out puts on the bench. A rack comes whole, with what sits on its shelves beside it;
 * a shelf or a wall comes as the boxes on it, so each can be pushed back on its own. Kept in order, once each. */
export function pullOut(view: ClosetView, targets: readonly BenchItem[], already: readonly BenchItem[] = []): BenchItem[] {
  const out: BenchItem[] = [...already];
  const has = (i: BenchItem) => out.some((o) => o.kind === i.kind && o.id === i.id);
  const add = (i: BenchItem) => {
    if (!has(i)) out.push(i);
  };
  for (const t of targets) {
    if (t.kind === 'rack') {
      const rack = findRack(view, t.id);
      if (!rack) continue;
      add(t);
      for (const s of rack.shelves ?? []) for (const o of s.occupants) if (o.chassis) add({ kind: 'chassis', id: o.chassis.id });
    } else if (t.kind === 'shelf') {
      for (const o of findShelf(view, t.id)?.shelf.occupants ?? []) if (o.chassis) add({ kind: 'chassis', id: o.chassis.id });
    } else if (t.kind === 'surface') {
      const found: BenchItem[] = [];
      const surface = (view.surfaces ?? []).find((s) => s.id === t.id);
      if (surface) fixtureIds(surface.fixtures, found);
      found.forEach(add);
    } else if (findDevice(view, t.id)) {
      add(t);
    }
  }
  return out;
}

/** The bench without one block: a rack takes the boxes from its shelves with it. */
export function pushBack(view: ClosetView, items: readonly BenchItem[], key: string): BenchItem[] {
  const [kind, ...rest] = key.split(':');
  const id = rest.join(':');
  if (kind === 'rack') {
    const onShelves = new Set((findRack(view, id)?.shelves ?? []).flatMap((s) => s.occupants.map((o) => o.id)));
    return items.filter((i) => !(i.kind === 'rack' && i.id === id) && !(i.kind === 'chassis' && onShelves.has(i.id)));
  }
  return items.filter((i) => !(i.kind === kind && i.id === id));
}

/** One line of Bring in…'s list. */
export interface BringRow {
  item: BenchItem;
  name: string;
  /** What it is and where it lives: "rack · 12U", "switch · R1 · U5". */
  detail: string;
}

/** Everything in the design that could come onto the bench and is not on it yet, best match first. */
export function bringInRows(view: ClosetView, query: string, onBench: readonly BenchItem[], limit = 30): BringRow[] {
  const taken = new Set(onBench.map((i) => `${i.kind}:${i.id}`));
  const rackOf = new Map<string, string>();
  for (const i of onBench) if (i.kind === 'rack') for (const c of rackDevices(findRack(view, i.id) ?? { chassis: [] })) rackOf.set(c.id, i.id);
  const rows: BringRow[] = [];
  for (const r of view.racks) rows.push({ item: { kind: 'rack', id: r.id }, name: r.label || 'Rack', detail: `rack · ${r.heightU}U` });
  for (const s of view.surfaces ?? []) rows.push({ item: { kind: 'surface', id: s.id }, name: s.label || 'Wall', detail: `${s.form} · ${s.fixtures.length} on it` });
  for (const r of view.racks) for (const s of r.shelves ?? []) rows.push({ item: { kind: 'shelf', id: s.id }, name: s.label || 'Shelf', detail: `shelf · ${r.label || 'Rack'} · ${s.occupants.length} on it` });
  const devices = new Set<string>();
  for (const r of view.racks) {
    for (const c of rackDevices(r)) devices.add(c.id);
    for (const s of r.shelves ?? []) for (const o of s.occupants) if (o.chassis) devices.add(o.chassis.id);
  }
  const walk = (fs: readonly FixtureView[]) => fs.forEach((f) => (f.chassis && devices.add(f.chassis.id), walk(f.fixtures)));
  for (const s of view.surfaces ?? []) walk(s.fixtures);
  for (const c of view.unplaced) devices.add(c.id);
  for (const id of devices) {
    const found = findDevice(view, id);
    if (!found) continue;
    const c = found.chassis;
    const what = c.role ?? (c.model || 'device');
    rows.push({ item: { kind: 'chassis', id }, name: c.hostname || 'unnamed', detail: `${what} · ${livesAt(view, id)?.lives ?? ''}` });
  }
  const q = query.trim().toLowerCase();
  const score = (r: BringRow): number => {
    if (q === '') return 1;
    const n = r.name.toLowerCase();
    if (n === q) return 4;
    if (n.startsWith(q)) return 3;
    if (n.includes(q)) return 2;
    return r.detail.toLowerCase().includes(q) ? 1 : 0;
  };
  return rows
    .filter((r) => !taken.has(`${r.item.kind}:${r.item.id}`) && !(r.item.kind === 'chassis' && rackOf.has(r.item.id)))
    .map((r) => ({ r, s: score(r) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s || a.r.name.localeCompare(b.r.name, undefined, { numeric: true }))
    .slice(0, limit)
    .map((x) => x.r);
}

/** The bench's header words: "R1 and 2 boxes pulled out". */
export function benchSummary(view: ClosetView, items: readonly BenchItem[]): string {
  const racks = items.filter((i) => i.kind === 'rack').map((i) => findRack(view, i.id)?.label || 'a rack');
  const boxes = items.filter((i) => i.kind === 'chassis').length;
  const parts = [...racks];
  if (boxes > 0) parts.push(boxes === 1 ? (racks.length > 0 ? '1 box' : (findDevice(view, items.find((i) => i.kind === 'chassis')!.id)?.chassis.hostname || '1 box')) : `${boxes} boxes`);
  if (parts.length === 0) return 'Nothing pulled out';
  const said = parts.length === 1 ? parts[0]! : `${parts.slice(0, -1).join(', ')} and ${parts[parts.length - 1]}`;
  return `${said} pulled out`;
}
