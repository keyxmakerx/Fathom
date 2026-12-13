// Answers the relational words (sign-off d48) over one design: which devices a relation reaches, how, and in how
// many hops; grouping; and narrowing any Inventory list to what touches them. Pure: reads the view, the place index,
// the Devices rows and (only when a step needs it) the network derivation. Writes nothing.
//
// A drawn path follows drawn cables, through patch panels (`cablePath.ts`, the canvas's own walk), and drawn lines
// between boxes. It never reads policy: Fathom does not say whether traffic would pass.

import { rackDevices, type ClosetView, type FixtureView } from '../../document/view';
import { parseCidr, parseIpv4, rangeOf } from '../../document/ipam';
import type { NetworksDerived } from '../../document/networks-derive';
import { cablePath } from './cablePath';
import type { InvRow, Kind } from './kinds';
import type { PlaceIndex } from './placeIndex';
import { compileQuery, type QueryError, type Term } from './query';
import { filterRows, probeOf, type Filtered, type QuerySchema } from './rowQuery';
import { GROUPS, THOSE, anchorWords, relationSpec, type Anchor, type GroupKey, type RelationKey } from './relateWords';

export interface RelateInput {
  view: ClosetView;
  idx: PlaceIndex;
  /** Every device row in the design, Where not applied: a path runs through devices outside it. */
  devices: readonly InvRow[];
  /** The network derivation, asked for only by a step that needs addresses or VLANs. */
  networks: () => NetworksDerived;
}

interface Link {
  to: string;
  /** The near device's port, the far device's port; empty for a drawn line. */
  port: string;
  farPort: string;
  /** The cables of the run, end to end; empty for a drawn line. */
  cables: readonly string[];
}

export interface Hit {
  /** Drawn hops from the start; null where the relation has no hops. */
  hops: number | null;
  how: string;
  /** Devices (row keys) and cables on this one's last step towards the start, for Show on canvas. */
  via: readonly string[];
  cables: readonly string[];
  /** A drawn path's hit for the device one step nearer the start, whose route carries on from there. */
  up?: Hit;
}

export interface RelateGraph {
  rows: ReadonlyMap<string, InvRow>;
  name(key: string): string;
  /** A host id (chassis, shelf occupant or fixture) to its Devices row key. */
  keyOfHost: ReadonlyMap<string, string>;
  keyOfDevice: ReadonlyMap<string, string>;
  links(key: string, linesToo: boolean): readonly Link[];
  /** Device row keys at either end of the run a cable sits on. */
  runEnds(cableId: string): readonly string[];
  vendorOf(key: string): string;
  networks(): NetworksDerived;
}

const hostOfRow = (r: InvRow): string => r.selection?.id ?? r.ids.chassisId ?? '';

export function buildRelateGraph(input: RelateInput): RelateGraph {
  const { view, idx, devices } = input;
  const rows = new Map(devices.map((r) => [r.key, r]));
  const keyOfHost = new Map<string, string>();
  const keyOfDevice = new Map<string, string>();
  for (const r of devices) {
    keyOfHost.set(hostOfRow(r), r.key);
    if (r.ids.chassisId) keyOfHost.set(r.ids.chassisId, r.key);
    if (r.deviceNodeId) keyOfDevice.set(r.deviceNodeId, r.key);
  }

  let cableLinks: Map<string, Link[]> | null = null;
  let lineLinks: Map<string, Link[]> | null = null;
  const ends = new Map<string, string[]>();
  const add = (m: Map<string, Link[]>, from: string, link: Link) => {
    const list = m.get(from) ?? [];
    list.push(link);
    m.set(from, list);
  };
  const cablesOnce = (): Map<string, Link[]> => {
    if (cableLinks) return cableLinks;
    cableLinks = new Map();
    const done = new Set<string>();
    for (const c of view.cables) {
      if (done.has(c.id)) continue;
      const path = cablePath(view, idx, c.id);
      if (!path) continue;
      const run = path.cables.map((x) => x.id);
      run.forEach((id) => done.add(id));
      const first = path.stations[0]!;
      const last = path.stations[path.stations.length - 1]!;
      const a = first.kind === 'end' ? keyOfHost.get(first.hostId) : undefined;
      const b = last.kind === 'end' ? keyOfHost.get(last.hostId) : undefined;
      const runEnds = [a, b].filter((k): k is string => !!k);
      for (const id of run) ends.set(id, runEnds);
      if (!a || !b || a === b) continue;
      const pa = first.ports[0]?.label ?? '';
      const pb = last.ports[last.ports.length - 1]?.label ?? '';
      add(cableLinks, a, { to: b, port: pa, farPort: pb, cables: run });
      add(cableLinks, b, { to: a, port: pb, farPort: pa, cables: [...run].reverse() });
    }
    return cableLinks;
  };
  const linesOnce = (): Map<string, Link[]> => {
    if (lineLinks) return lineLinks;
    lineLinks = new Map();
    for (const l of view.lines) {
      const a = keyOfHost.get(l.aId);
      const b = keyOfHost.get(l.bId);
      if (!a || !b || a === b) continue;
      add(lineLinks, a, { to: b, port: '', farPort: '', cables: [] });
      add(lineLinks, b, { to: a, port: '', farPort: '', cables: [] });
    }
    return lineLinks;
  };

  const vendors = new Map<string, string>();
  const noteVendor = (hostId: string, vendor: string | undefined) => {
    const k = keyOfHost.get(hostId);
    if (k && vendor) vendors.set(k, vendor);
  };
  const walk = (fixtures: readonly FixtureView[]) => {
    for (const f of fixtures) {
      noteVendor(f.id, f.chassis?.vendor);
      walk(f.fixtures);
    }
  };
  for (const row of view.rows) {
    for (const rack of row.racks) {
      for (const c of rackDevices(rack)) noteVendor(c.id, c.vendor);
      for (const s of rack.shelves) for (const o of s.occupants) noteVendor(o.id, o.chassis?.vendor);
    }
  }
  for (const s of view.surfaces) walk(s.fixtures);
  for (const c of view.unplaced) noteVendor(c.id, c.vendor);

  let nets: NetworksDerived | null = null;
  return {
    rows,
    name: (key) => rows.get(key)?.title ?? key,
    keyOfHost,
    keyOfDevice,
    links: (key, linesToo) => [...(cablesOnce().get(key) ?? []), ...(linesToo ? (linesOnce().get(key) ?? []) : [])],
    runEnds: (cableId) => {
      cablesOnce();
      return ends.get(cableId) ?? [];
    },
    vendorOf: (key) => vendors.get(key) ?? '',
    networks: () => (nets ??= input.networks()),
  };
}

// ---------------------------------------------------------------------------
// Anchors

const bare = (address: string): string => address.split('/')[0]!.trim().toLowerCase();

/** Every address a device holds, without its length, with the prefix it was written in where it had one. */
function addressesOf(g: RelateGraph): Map<string, Array<{ address: string; cidr: string | null }>> {
  const out = new Map<string, Array<{ address: string; cidr: string | null }>>();
  const put = (key: string | undefined, address: string | undefined, cidr: string | null) => {
    if (!key || !address) return;
    const list = out.get(key) ?? [];
    if (!list.some((x) => x.address === bare(address))) list.push({ address: bare(address), cidr });
    out.set(key, list);
  };
  const n = g.networks();
  for (const s of n.subnetRows) for (const m of s.members) put(g.keyOfDevice.get(m.deviceId), m.address, s.prefix);
  for (const v of n.vlanRows) for (const m of v.members) put(g.keyOfDevice.get(m.deviceId), m.address, v.cidr ?? null);
  for (const [key, r] of g.rows) if (r.cells.mgmt) put(key, r.cells.mgmt, r.cells.mgmt.includes('/') ? r.cells.mgmt : null);
  return out;
}

interface Resolved {
  keys: Set<string>;
  /** The address itself, for "same network" when no device holds it. */
  address?: string;
  /** The VLAN id, for VLAN relations. */
  vlan?: number;
  tag?: string;
}

function resolveAnchor(g: RelateGraph, a: Exclude<Anchor, { kind: 'those' }>): Resolved | string {
  const v = a.value.trim();
  if (v === '') return 'say what it starts from';
  const lv = v.toLowerCase();
  if (a.kind === 'device') {
    const keys = new Set([...g.rows].filter(([, r]) => r.title.toLowerCase() === lv || (r.cells.name ?? '').toLowerCase() === lv).map(([k]) => k));
    return keys.size ? { keys } : `no device is named “${v}”`;
  }
  if (a.kind === 'tag') {
    const keys = new Set([...g.rows].filter(([, r]) => r.tags.some((t) => t.toLowerCase() === lv)).map(([k]) => k));
    return { keys, tag: v };
  }
  if (a.kind === 'vlan') {
    const id = Number(v);
    const rows = g.networks().vlanRows.filter((r) => (Number.isInteger(id) ? r.vlanId === id : (r.name ?? '').toLowerCase() === lv));
    if (rows.length === 0) return `there is no VLAN ${v} in this design`;
    const keys = new Set(rows.flatMap((r) => r.members.map((m) => g.keyOfDevice.get(m.deviceId))).filter((k): k is string => !!k));
    return { keys, vlan: rows[0]!.vlanId };
  }
  const want = bare(v);
  const keys = new Set<string>();
  for (const [key, list] of addressesOf(g)) if (list.some((x) => x.address === want)) keys.add(key);
  return { keys, address: want };
}

// ---------------------------------------------------------------------------
// Relations

type Hits = Map<string, Hit>;

/** What a drawn route needs for its words, built from its parent's: the nearest three names, the start's, the count. */
interface Trail {
  near: readonly string[];
  origin: string;
  n: number;
}

function pathTo(g: RelateGraph, from: ReadonlySet<string>): Hits {
  const out: Hits = new Map();
  // Breadth first from every start at once; each device keeps the hop that first reached it, and builds its route
  // from the device it was reached from, so a long chain costs one step per device.
  const trails = new Map<string, Trail>();
  const seen = new Set(from);
  let frontier = [...from];
  let hops = 0;
  while (frontier.length > 0) {
    hops += 1;
    const next: string[] = [];
    for (const at of frontier) {
      const parent = trails.get(at);
      const here = g.name(at);
      const trail: Trail = parent ? { near: [here, ...parent.near].slice(0, 3), origin: parent.origin, n: parent.n + 1 } : { near: [here], origin: here, n: 1 };
      for (const link of g.links(at, true)) {
        if (seen.has(link.to)) continue;
        seen.add(link.to);
        trails.set(link.to, trail);
        next.push(link.to);
        const chain = trail.n > 3 ? [trail.near[0]!, '…', trail.origin] : trail.near;
        const start = link.farPort || (link.cables.length === 0 ? 'drawn line' : '');
        out.set(link.to, { hops, how: [start, ...chain].filter((x) => x !== '').join(' → '), via: [at], cables: link.cables, up: out.get(at) });
      }
    }
    frontier = next;
  }
  return out;
}

function cabledTo(g: RelateGraph, from: ReadonlySet<string>): Hits {
  const out: Hits = new Map();
  for (const at of from) {
    for (const link of g.links(at, false)) {
      if (from.has(link.to) || out.has(link.to)) continue;
      const far = [link.port, g.name(at)].filter((x) => x !== '').join(' on ');
      out.set(link.to, { hops: 1, how: `${link.farPort || 'port'} → ${far}`, via: [at], cables: link.cables });
    }
  }
  return out;
}

function sameRack(g: RelateGraph, idx: PlaceIndex, from: ReadonlySet<string>): Hits {
  const rackOf = (key: string) => idx.hosts.get(hostOfRow(g.rows.get(key)!))?.rackId ?? '';
  const racks = new Set([...from].map(rackOf).filter((r) => r !== ''));
  const out: Hits = new Map();
  for (const key of g.rows.keys()) {
    if (from.has(key) || !racks.has(rackOf(key))) continue;
    out.set(key, { hops: null, how: `in ${idx.racks.get(rackOf(key))?.rack ?? 'the rack'}`, via: [], cables: [] });
  }
  return out;
}

function sameNetwork(g: RelateGraph, from: Resolved): Hits {
  const n = g.networks();
  const addrs = addressesOf(g);
  const mine = new Set<string>(from.address ? [from.address] : []);
  for (const k of from.keys) for (const x of addrs.get(k) ?? []) mine.add(x.address);
  const holds = (prefix: string): boolean => {
    const p = parseCidr(prefix);
    if (!p) return false;
    const r = rangeOf(p.ip, p.len);
    return [...mine].some((a) => {
      const ip = parseIpv4(a);
      return ip !== undefined && ip >= r.base && ip < r.base + r.size;
    });
  };
  const out: Hits = new Map();
  const put = (deviceId: string, how: string) => {
    const key = g.keyOfDevice.get(deviceId);
    if (key && !from.keys.has(key) && !out.has(key)) out.set(key, { hops: null, how, via: [], cables: [] });
  };
  for (const s of n.subnetRows) if (holds(s.prefix)) for (const m of s.members) put(m.deviceId, s.prefix);
  for (const v of n.vlanRows) {
    const access = v.members.some((m) => m.mode !== 'trunk' && from.keys.has(g.keyOfDevice.get(m.deviceId) ?? ''));
    if (from.vlan === v.vlanId || access || (v.cidr && holds(v.cidr))) for (const m of v.members) if (m.mode !== 'trunk') put(m.deviceId, `VLAN ${v.vlanId}`);
  }
  return out;
}

function memberOf(g: RelateGraph, a: Anchor, from: Resolved): Hits | string {
  const out: Hits = new Map();
  if (a.kind === 'vlan' && from.vlan !== undefined) {
    for (const v of g.networks().vlanRows) {
      if (v.vlanId !== from.vlan) continue;
      for (const m of v.members) {
        const key = g.keyOfDevice.get(m.deviceId);
        if (key && !out.has(key)) out.set(key, { hops: null, how: `VLAN ${v.vlanId}${m.mode ? `, ${m.mode}` : ''} on ${m.interfaceLabel}`, via: [], cables: [] });
      }
    }
    return out;
  }
  if (a.kind === 'tag') {
    for (const k of from.keys) out.set(k, { hops: null, how: `tag ${from.tag}`, via: [], cables: [] });
    return out;
  }
  return '“member of” starts from a VLAN or a tag';
}

function trunksOf(g: RelateGraph, from: Resolved): Hits {
  const out: Hits = new Map();
  for (const v of g.networks().vlanRows) {
    for (const m of v.members) {
      if (m.mode !== 'trunk') continue;
      const key = g.keyOfDevice.get(m.deviceId);
      const far = m.farDeviceId ? g.keyOfDevice.get(m.farDeviceId) : undefined;
      if (from.vlan === v.vlanId && key && !out.has(key)) out.set(key, { hops: null, how: `trunk ${m.interfaceLabel}`, via: [], cables: m.cableId ? [m.cableId] : [] });
      if (from.vlan !== undefined) continue;
      if (key && far && from.keys.has(key) && !from.keys.has(far) && !out.has(far)) out.set(far, { hops: 1, how: `trunk ${m.farInterfaceLabel ?? ''} → ${g.name(key)} ${m.interfaceLabel}`.replace(/\s+/g, ' '), via: [key], cables: m.cableId ? [m.cableId] : [] });
      if (key && far && from.keys.has(far) && !from.keys.has(key) && !out.has(key)) out.set(key, { hops: 1, how: `trunk ${m.interfaceLabel} → ${g.name(far)}`, via: [far], cables: m.cableId ? [m.cableId] : [] });
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// Running a line

export interface RelateRun {
  /** Device row keys left at the end, in Devices order. */
  keys: string[];
  hits: ReadonlyMap<string, Hit>;
  /** The starts of every relation, for Show on canvas. */
  starts: ReadonlySet<string>;
  errors: QueryError[];
  group: GroupKey | null;
}

/**
 * Steps left to right over the design's devices. A condition narrows; a relation from a thing keeps what it reaches
 * (both must hold); a relation from `those` moves to what the results so far reach. `schema` is the Devices list's,
 * for conditions; null leaves conditions to the caller (another list asks them of its own rows).
 */
export function runRelations(g: RelateGraph, idx: PlaceIndex, terms: readonly Term[], schema: QuerySchema | null): RelateRun {
  let set = new Set(g.rows.keys());
  let hits = new Map<string, Hit>();
  const starts = new Set<string>();
  const errors: QueryError[] = [];
  let group: GroupKey | null = null;
  let steps = 0;
  for (const t of terms) {
    if (t.type === 'groupby') {
      group = t.group;
      continue;
    }
    if (t.type !== 'relation') {
      if (!schema) continue;
      const keep = compileQuery([t], schema.fields);
      set = new Set([...set].filter((k) => keep(probeOf(schema, g.rows.get(k)!))));
      continue;
    }
    const fail = (why: string) => errors.push({ raw: t.raw, message: `${t.raw}: ${why}.` });
    let from: Resolved;
    if (t.anchor.kind === 'those') {
      if (steps === 0) {
        fail(`“${THOSE}” means the results so far, and there are none yet. Start from an address, a VLAN, a device or a tag`);
        continue;
      }
      from = { keys: new Set(set) };
    } else {
      const r = resolveAnchor(g, t.anchor);
      if (typeof r === 'string') {
        fail(r);
        set = new Set();
        steps += 1;
        continue;
      }
      from = r;
    }
    from.keys.forEach((k) => starts.add(k));
    let reached: Hits | string;
    switch (t.relation as RelationKey) {
      case 'path-to':
        reached = pathTo(g, from.keys);
        break;
      case 'cabled-to':
        reached = cabledTo(g, from.keys);
        break;
      case 'same-rack':
        reached = sameRack(g, idx, from.keys);
        break;
      case 'same-network':
        reached = sameNetwork(g, from);
        break;
      case 'member-of':
        reached = memberOf(g, t.anchor, from);
        break;
      case 'trunks-of':
        reached = trunksOf(g, from);
        break;
    }
    steps += 1;
    if (typeof reached === 'string') {
      fail(reached);
      set = new Set();
      continue;
    }
    const isThose = t.anchor.kind === 'those';
    const next = new Set<string>();
    for (const k of reached.keys()) if (isThose || set.has(k)) next.add(k);
    set = next;
    const merged = new Map<string, Hit>();
    for (const k of set) merged.set(k, reached.get(k) ?? hits.get(k)!);
    hits = merged;
  }
  const keys = [...g.rows.keys()].filter((k) => set.has(k));
  return { keys, hits, starts, errors, group };
}

/** A sentence for the result's head: "with a drawn path to 10.0.20.15 (cam-porch)". */
export function startWords(g: RelateGraph, terms: readonly Term[]): string {
  const first = terms.find((t) => t.type === 'relation');
  if (!first || first.type !== 'relation') return '';
  const a = first.anchor;
  let named = '';
  if (a.kind === 'address') {
    const r = resolveAnchor(g, a);
    if (typeof r !== 'string' && r.keys.size > 0) named = ` (${[...r.keys].map((k) => g.name(k)).join(', ')})`;
  }
  return `${relationSpec(first.relation).reads} ${anchorWords(a)}${named}`;
}

// ---------------------------------------------------------------------------
// Grouping

export interface ResultGroup {
  label: string;
  keys: string[];
}

const typeWord = (role: string): string => (role ? role.replace(/_/g, ' ') : '');

/** Results under each value of a grouping. A device in two subnets, VLANs or tags is listed under each. */
export function groupKeys(g: RelateGraph, idx: PlaceIndex, keys: readonly string[], group: GroupKey | null): ResultGroup[] {
  if (!group) return [{ label: '', keys: [...keys] }];
  const word = GROUPS.find((x) => x.key === group)!.label;
  const none = `No ${word}`;
  let valuesOf: (key: string) => string[];
  const place = (key: string) => idx.hosts.get(hostOfRow(g.rows.get(key)!));
  if (group === 'rack') valuesOf = (k) => [[place(k)?.rack, place(k)?.row].filter((x) => !!x).join(' · ')];
  else if (group === 'row') valuesOf = (k) => [place(k)?.row ?? ''];
  else if (group === 'site') valuesOf = (k) => [place(k)?.site ?? ''];
  else if (group === 'type') valuesOf = (k) => [typeWord(g.rows.get(k)!.cells.role ?? '')];
  else if (group === 'model') valuesOf = (k) => [g.rows.get(k)!.cells.model ?? ''];
  else if (group === 'vendor') valuesOf = (k) => [g.vendorOf(k)];
  else if (group === 'tag') valuesOf = (k) => [...g.rows.get(k)!.tags];
  else {
    const by = new Map<string, Set<string>>();
    const n = g.networks();
    const put = (deviceId: string, v: string) => {
      const k = g.keyOfDevice.get(deviceId);
      if (!k) return;
      const s = by.get(k) ?? new Set<string>();
      s.add(v);
      by.set(k, s);
    };
    if (group === 'subnet') for (const s of n.subnetRows) for (const m of s.members) put(m.deviceId, s.prefix);
    else for (const v of n.vlanRows) for (const m of v.members) put(m.deviceId, v.name ? `VLAN ${v.vlanId} · ${v.name}` : `VLAN ${v.vlanId}`);
    valuesOf = (k) => [...(by.get(k) ?? [])];
  }
  const groups = new Map<string, string[]>();
  for (const k of keys) {
    const vs = valuesOf(k).filter((v) => v !== '');
    for (const v of vs.length ? vs : [none]) {
      const list = groups.get(v) ?? [];
      list.push(k);
      groups.set(v, list);
    }
  }
  return [...groups]
    .sort(([a], [b]) => (a === none ? 1 : b === none ? -1 : a.localeCompare(b, undefined, { numeric: true })))
    .map(([label, ks]) => ({ label, keys: ks }));
}

// ---------------------------------------------------------------------------
// Inventory's lists

/** The lists relation words narrow; elsewhere a relation word is named as not understood. */
export const RELATED_KINDS: ReadonlySet<Kind> = new Set<Kind>(['devices', 'ports', 'cables', 'racks']);

/** Whether a row touches a device in the set: the device itself, a port on it, a cable run ending at it, its rack. */
function touches(g: RelateGraph, idx: PlaceIndex, kind: Kind, row: InvRow, set: ReadonlySet<string>, racks: ReadonlySet<string>): boolean {
  if (kind === 'devices') return set.has(row.key);
  if (kind === 'ports') {
    const host = idx.portById.get(row.key.slice('port:'.length))?.hostId;
    return !!host && set.has(g.keyOfHost.get(host) ?? '');
  }
  if (kind === 'cables') return !!row.ids.cableId && g.runEnds(row.ids.cableId).some((k) => set.has(k));
  if (kind === 'racks') return !!row.ids.rackId && racks.has(row.ids.rackId);
  return true;
}

/**
 * `filterRows`, with the relation words answered. In the Devices list the steps run left to right; in another list
 * the relation words pick devices among themselves, and the list keeps what touches them as well as its own terms.
 * `graph` is asked for only when the line holds a relation.
 */
export function filterRelated(rows: readonly InvRow[], schema: QuerySchema, q: string, kind: Kind, graph: () => RelateGraph | null, idx: PlaceIndex): Filtered & { run: RelateRun | null } {
  const plain = filterRows(rows, schema, q);
  const rel = plain.parsed.terms.filter((t) => t.type === 'relation');
  if (rel.length === 0) return { ...plain, run: null };
  const g = RELATED_KINDS.has(kind) ? graph() : null;
  if (!g) {
    const errors = rel.map((t) => ({ raw: t.raw, message: `${t.raw}: relations narrow the Devices, Ports, Cables and Racks lists only.` }));
    return { rows: plain.rows, parsed: { ...plain.parsed, errors: [...plain.parsed.errors, ...errors] }, run: null };
  }
  const run = runRelations(g, idx, plain.parsed.terms, kind === 'devices' ? schema : null);
  const set = new Set(run.keys);
  const racks = new Set<string>();
  if (kind === 'racks') for (const k of set) {
    const r = idx.hosts.get(hostOfRow(g.rows.get(k)!))?.rackId;
    if (r) racks.add(r);
  }
  const kept = plain.rows.filter((r) => touches(g, idx, kind, r, set, racks));
  return { rows: kept, parsed: { ...plain.parsed, errors: [...plain.parsed.errors, ...run.errors] }, run };
}

/** What Show on canvas keeps lit: the canonical device ids of the results, their starts and the devices between,
 * and the cables of every path. */
export function canvasKeys(g: RelateGraph, run: RelateRun): Set<string> {
  const out = new Set<string>();
  const device = (k: string) => {
    const id = g.rows.get(k)?.deviceNodeId;
    if (id) out.add(id);
  };
  // A drawn route is walked up to the start once: two results sharing a stretch stop where they meet.
  const walked = new Set<Hit>();
  for (const k of run.keys) {
    device(k);
    for (let h = run.hits.get(k); h && !walked.has(h); h = h.up) {
      walked.add(h);
      h.via.forEach(device);
      h.cables.forEach((c) => out.add(c));
    }
  }
  if (run.keys.length > 0) run.starts.forEach(device);
  return out;
}
