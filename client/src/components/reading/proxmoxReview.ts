// What a Proxmox reading says against what the design says (ADR-0095 §4, card d57). Pure, no
// React. One row per node, bridge and guest: Match, New, Differ, Moved, or Gone. Nodes are matched
// by name; guests by their number on the nodes of the cluster, then by a NIC's MAC. "Gone" is a
// guest the design has on one of those nodes that Proxmox no longer lists: it is never ticked for
// you. Accepting writes the ticked rows as one undo step; nothing is written until then.

import { foldIntoOneBatch } from '../../document/bulk';
import { begin, createFreeBox, finish } from '../../document/freeform';
import {
  addGuest,
  bridgesOf,
  guestsOf,
  removeGuest,
  updateGuest,
  writeBridge,
  type BridgeFacts,
  type GuestFacts,
  type GuestState,
  type GuestView,
  type NicFacts,
} from '../../document/guests';
import { asString, fieldValue, parseNodeId, readDeviceFields, type Document } from '../../document/model';
import type { Actor } from '../../document/networks';
import { viewOf } from '../../document/view';
import { openCanvasSpots } from '../racks/canvasSpots';

// ---------------------------------------------------------------------------
// The reading, as the reader wrote it (helpers/reader/src/proxmox.rs, `walk`)

export interface ProxmoxInterface {
  name: string;
  type: string;
  ports: string[];
  members: string[];
  bondMode: string | null;
  vlanAware: boolean;
  addresses: string[];
}

export interface ProxmoxNode {
  name: string;
  online: boolean;
  local: boolean;
  /** `null` when the node's network was not read (it was off, or the call failed). */
  interfaces: ProxmoxInterface[] | null;
}

export interface ProxmoxNic {
  name: string;
  mac: string | null;
  bridge: string | null;
  tag: number | null;
  addresses: string[];
}

export interface ProxmoxGuest {
  vmid: number;
  node: string;
  type: 'qemu' | 'lxc';
  status: GuestState;
  template: boolean;
  name: string | null;
  /** `null` when its config was not read. */
  nics: ProxmoxNic[] | null;
}

export interface ProxmoxReading {
  version: string | null;
  cluster: string | null;
  nodes: ProxmoxNode[];
  guests: ProxmoxGuest[];
}

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);
const strOr = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null);
const strs = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []);
const STATUS: readonly GuestState[] = ['running', 'stopped', 'paused', 'other'];

function readNic(v: unknown): ProxmoxNic | null {
  if (!isObj(v) || typeof v.name !== 'string') return null;
  const tag = typeof v.tag === 'number' && Number.isInteger(v.tag) ? v.tag : null;
  return { name: v.name, mac: strOr(v.mac), bridge: strOr(v.bridge), tag, addresses: strs(v.addresses) };
}

/** The reading, or `null` when it is not one the reader writes. */
export function readProxmox(raw: unknown): ProxmoxReading | null {
  if (!isObj(raw) || !Array.isArray(raw.nodes) || !Array.isArray(raw.guests)) return null;
  const nodes: ProxmoxNode[] = [];
  for (const n of raw.nodes) {
    if (!isObj(n) || typeof n.name !== 'string' || n.name === '' || nodes.some((x) => x.name === n.name)) continue;
    const interfaces = Array.isArray(n.interfaces)
      ? n.interfaces.filter(isObj).flatMap((i): ProxmoxInterface[] =>
          typeof i.name === 'string'
            ? [{ name: i.name, type: typeof i.type === 'string' ? i.type : 'other', ports: strs(i.ports), members: strs(i.members), bondMode: strOr(i.bondMode), vlanAware: i.vlanAware === true, addresses: strs(i.addresses) }]
            : [],
        )
      : null;
    nodes.push({ name: n.name, online: n.online === true, local: n.local === true, interfaces });
  }
  const guests: ProxmoxGuest[] = [];
  for (const g of raw.guests) {
    if (!isObj(g) || typeof g.vmid !== 'number' || !Number.isInteger(g.vmid) || g.vmid < 1 || typeof g.node !== 'string') continue;
    if (g.type !== 'qemu' && g.type !== 'lxc') continue;
    // A number is unique in a cluster; a second guest with it is not one Proxmox would list.
    if (guests.some((x) => x.vmid === g.vmid)) continue;
    const status = (STATUS as readonly unknown[]).includes(g.status) ? (g.status as GuestState) : 'other';
    const nics = Array.isArray(g.nics) ? g.nics.map(readNic).filter((x): x is ProxmoxNic => x !== null) : null;
    guests.push({ vmid: g.vmid, node: g.node, type: g.type, status, template: g.template === true, name: strOr(g.name), nics });
  }
  guests.sort((a, b) => a.vmid - b.vmid);
  return { version: strOr(raw.version), cluster: isObj(raw.cluster) ? strOr(raw.cluster.name) : null, nodes, guests };
}

// ---------------------------------------------------------------------------
// Rows

export type RowState = 'match' | 'new' | 'differ' | 'moved' | 'gone';

export interface ReviewRow {
  key: string;
  kind: 'node' | 'bridge' | 'guest';
  state: RowState;
  /** The thing's name, and the small words after it ("VM 104 · on pve-01"). */
  thing: string;
  sub: string;
  says: string;
  design: string;
  /** Whether accepting it writes anything. A Match row writes nothing. */
  writes: boolean;
  /** A node the design has: its tick lets this read change what is on it, and writes nothing itself. */
  gate: boolean;
  /** Ticked when the review opens. Never for Gone, and never for another node that is not a server. */
  ticked: boolean;
  /** The node rows this one waits on: a guest on a node the design does not have yet, or anything
   * that changes what is on another node of the cluster. */
  needs: string[];
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
const lower = (s: string) => s.toLowerCase();

function hostname(doc: Document, deviceId: string): string {
  const n = doc.nodes.find((x) => x.id === deviceId);
  return n ? (readDeviceFields(n).hostname ?? '') : '';
}

function roleOf(doc: Document, deviceId: string): string | null {
  const n = doc.nodes.find((x) => x.id === deviceId);
  return n ? (asString(fieldValue(n.fields, 'Device.role')) ?? null) : null;
}

function devicesByName(doc: Document): Map<string, string> {
  const out = new Map<string, string>();
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    const h = readDeviceFields(n).hostname;
    if (h && !out.has(lower(h))) out.set(lower(h), n.id);
  }
  return out;
}

/** Which design device each node of the reading is: the device read is the node that answered;
 * the others by name. A node the design does not have maps to `null`. */
export function nodeDevices(doc: Document, deviceId: string, reading: ProxmoxReading): Map<string, string | null> {
  const byName = devicesByName(doc);
  const out = new Map<string, string | null>();
  for (const n of reading.nodes) {
    if (n.local) out.set(n.name, deviceId);
    else {
      const id = byName.get(lower(n.name)) ?? null;
      out.set(n.name, id === deviceId ? null : id);
    }
  }
  // A reading without a node marked local (one node, read by address) is the device read.
  if (![...out.values()].includes(deviceId) && reading.nodes.length === 1) out.set(reading.nodes[0]!.name, deviceId);
  return out;
}

function bridgeFacts(node: ProxmoxNode, bridge: ProxmoxInterface): BridgeFacts {
  const byName = new Map((node.interfaces ?? []).map((i) => [i.name, i]));
  return {
    name: bridge.name,
    vlanAware: bridge.vlanAware,
    ports: bridge.ports.map((p) => {
      const i = byName.get(p);
      return { name: p, bond: i && (i.type === 'bond' || i.type === 'OVSBond') ? { mode: i.bondMode, members: i.members } : null };
    }),
  };
}

function bridgeWords(f: BridgeFacts): string {
  const on = f.ports.map((p) => (p.bond ? `${p.name} (${p.bond.members.join(', ')})` : p.name));
  return `bridge${on.length > 0 ? ` on ${on.join(', ')}` : ', on nothing'}${f.vlanAware ? ', VLAN-aware' : ''}`;
}

function bridgeSame(a: BridgeFacts, b: BridgeFacts): boolean {
  const key = (f: BridgeFacts) => JSON.stringify([f.vlanAware, f.ports.map((p) => [p.name, p.bond ? [...p.bond.members].sort() : null]).sort()]);
  return key(a) === key(b);
}

function guestFacts(g: ProxmoxGuest): GuestFacts {
  return {
    name: g.name ?? `${g.type === 'lxc' ? 'ct' : 'vm'}-${g.vmid}`,
    vmid: g.vmid,
    type: g.type === 'lxc' ? 'container' : 'vm',
    state: g.status,
    template: g.template,
    nics: g.nics === null ? null : g.nics.map((n): NicFacts => ({ name: n.name, mac: n.mac, tag: n.tag, addresses: n.addresses, bridge: n.bridge })),
  };
}

const typeWord = (t: 'vm' | 'container' | null) => (t === 'container' ? 'CT' : 'VM');

function shortMac(mac: string): string {
  const p = mac.toUpperCase().split(':');
  return p.length === 6 ? `${p[0]}:${p[1]}:${p[2]}:…:${p[5]}` : mac;
}

function guestWords(g: ProxmoxGuest): string {
  const parts: string[] = [g.template ? 'template' : g.status];
  const nic = g.nics?.[0];
  if (nic) {
    const where = [nic.name, nic.bridge, nic.tag !== null ? `tag ${nic.tag}` : null].filter(Boolean).join(' ');
    const addr = nic.addresses[0]?.split('/')[0] ?? (nic.mac ? shortMac(nic.mac) : null);
    parts.push(where);
    if (addr) parts.push(addr);
    if ((g.nics?.length ?? 0) > 1) parts.push(`+${g.nics!.length - 1} more`);
  } else if (g.nics === null) parts.push('its settings were not read');
  return parts.join(' · ');
}

function designWords(v: GuestView, host: string): string {
  return `on ${host}${v.state && v.state !== 'running' ? `, ${v.state}` : ''}`;
}

function differs(v: GuestView, f: GuestFacts): string[] {
  const out: string[] = [];
  if (v.name !== f.name) out.push(`named ${v.name}`);
  if (v.type !== f.type) out.push(v.type === null ? 'no type' : `a ${v.type}`);
  if ((v.state ?? null) !== f.state) out.push(v.state ?? 'no state');
  if (v.template !== f.template) out.push(v.template ? 'a template' : 'not a template');
  if (v.vmid !== f.vmid) out.push(`number ${v.vmid ?? 'none'}`);
  if (f.nics !== null) {
    const nicKey = (n: { name: string; mac: string | null; tag: number | null; bridge: string | null; addresses: readonly string[] }) =>
      [n.name, (n.mac ?? '').toLowerCase(), n.tag ?? '', n.bridge ?? '', n.addresses.filter((a) => a.includes('.')).join(',')].join('|');
    const have = v.nics.map((n) => nicKey({ ...n, bridge: n.onName })).sort();
    const want = f.nics.map(nicKey).sort();
    if (have.join('\n') !== want.join('\n')) out.push(plural(v.nics.length, 'NIC', 'NICs') + (v.nics.length === f.nics.length ? ' set differently' : ''));
  }
  return out;
}

/** The design's guests on the cluster's nodes, and which of them each reading guest is: by its
 * number, then by a NIC's MAC when the design's guest of that number is not in the reading. */
function matchGuests(doc: Document, devices: Map<string, string | null>, reading: ProxmoxReading): { designGuests: GuestView[]; match: Map<number, GuestView> } {
  const clusterDevices = [...new Set([...devices.values()].filter((x): x is string => x !== null))];
  const designGuests = clusterDevices.flatMap((d) => guestsOf(doc, d));
  const byVmid = new Map<number, GuestView>();
  for (const g of designGuests) if (g.vmid !== null && !byVmid.has(g.vmid)) byVmid.set(g.vmid, g);
  const byMac = new Map<string, GuestView>();
  for (const g of designGuests) for (const nic of g.nics) if (nic.mac) byMac.set(nic.mac.toLowerCase(), g);
  const listed = new Set(reading.guests.map((g) => g.vmid));
  const claimed = new Set<string>();
  const match = new Map<number, GuestView>();
  for (const g of reading.guests) {
    let found = byVmid.get(g.vmid);
    if (found && claimed.has(found.id)) found = undefined;
    if (!found) {
      for (const nic of g.nics ?? []) {
        const m = nic.mac ? byMac.get(nic.mac.toLowerCase()) : undefined;
        if (m && !claimed.has(m.id) && (m.vmid === null || !listed.has(m.vmid))) {
          found = m;
          break;
        }
      }
    }
    if (found) {
      claimed.add(found.id);
      match.set(g.vmid, found);
    }
  }
  return { designGuests, match };
}

/** The review: one row per node, bridge and guest, in that order. */
export function reviewProxmox(doc: Document, deviceId: string, reading: ProxmoxReading, incomplete: readonly string[] = []): ReviewRow[] {
  const rows: ReviewRow[] = [];
  const devices = nodeDevices(doc, deviceId, reading);
  const nodeKey = (name: string) => `node:${name}`;
  // A reading names its own cluster, and the read device's answer is all that vouches for it: a
  // device of the same name elsewhere in the design is changed only through its node row, which is
  // ticked for you only when that device is drawn as a server (attack round, card d57).
  const nodeOf = new Map<string, string>();
  for (const [name, id] of devices) if (id !== null && id !== deviceId) nodeOf.set(id, nodeKey(name));
  const via = (...ids: (string | null)[]) => [...new Set(ids.flatMap((id) => (id !== null && nodeOf.has(id) ? [nodeOf.get(id)!] : [])))];

  for (const n of reading.nodes) {
    const id = devices.get(n.name) ?? null;
    if (id === deviceId) continue;
    const bridges = (n.interfaces ?? []).filter((i) => i.type === 'bridge' || i.type === 'OVSBridge').length;
    const says = `node, ${n.online ? 'online' : 'off'}${bridges > 0 ? `, ${plural(bridges, 'bridge', 'bridges')}` : ''}`;
    if (id !== null) {
      const role = roleOf(doc, id);
      rows.push({ key: nodeKey(n.name), kind: 'node', state: 'match', thing: n.name, sub: 'node', says, design: `a ${role ?? 'device'} named ${hostname(doc, id)}`, writes: true, gate: true, ticked: role === 'server', needs: [] });
    } else rows.push({ key: nodeKey(n.name), kind: 'node', state: 'new', thing: n.name, sub: 'node', says, design: '—', writes: true, gate: false, ticked: true, needs: [] });
  }

  for (const n of reading.nodes) {
    const id = devices.get(n.name) ?? null;
    const have = id !== null ? bridgesOf(doc, id) : [];
    for (const i of n.interfaces ?? []) {
      if (i.type !== 'bridge' && i.type !== 'OVSBridge') continue;
      const f = bridgeFacts(n, i);
      const old = have.find((b) => b.name === i.name);
      const oldFacts: BridgeFacts | null = old
        ? { name: old.name, vlanAware: old.vlanAware, ports: old.ports.map((p) => ({ name: p.name, bond: p.bond ? { mode: null, members: p.bond.members.map((m) => m.name) } : null })) }
        : null;
      const state: RowState = oldFacts === null ? 'new' : bridgeSame(oldFacts, f) ? 'match' : 'differ';
      rows.push({
        key: `bridge:${n.name}:${i.name}`,
        kind: 'bridge',
        state,
        thing: `${n.name} · ${i.name}`,
        sub: '',
        says: bridgeWords(f),
        design: oldFacts === null ? '—' : bridgeWords(oldFacts),
        writes: state !== 'match',
        gate: false,
        ticked: state !== 'match',
        needs: id === null || id !== deviceId ? [nodeKey(n.name)] : [],
      });
    }
  }

  const { designGuests, match } = matchGuests(doc, devices, reading);
  const nameOfDevice = (id: string) => hostname(doc, id) || 'this device';

  for (const g of reading.guests) {
    const f = guestFacts(g);
    const host = devices.get(g.node) ?? null;
    const found = match.get(g.vmid);
    const sub = `${f.template ? 'template' : typeWord(f.type)} ${g.vmid} · on ${g.node}`;
    const onNode = host === null ? [nodeKey(g.node)] : via(host);
    if (!found) {
      rows.push({ key: `guest:${g.vmid}`, kind: 'guest', state: 'new', thing: f.name, sub, says: guestWords(g), design: '—', writes: true, gate: false, ticked: true, needs: onNode });
      continue;
    }
    const needs = [...new Set([...onNode, ...via(found.host)])];
    const moved = host !== null ? found.host !== host : true;
    if (moved) {
      rows.push({ key: `guest:${g.vmid}`, kind: 'guest', state: 'moved', thing: f.name, sub, says: `now on ${g.node}`, design: `${found.name !== f.name ? `${found.name} ` : ''}on ${nameOfDevice(found.host)}`, writes: true, gate: false, ticked: true, needs });
      continue;
    }
    const diff = differs(found, f);
    rows.push({
      key: `guest:${g.vmid}`,
      kind: 'guest',
      state: diff.length === 0 ? 'match' : 'differ',
      thing: f.name,
      sub,
      says: guestWords(g),
      design: diff.length === 0 ? designWords(found, nameOfDevice(found.host)) : diff.join(', '),
      writes: diff.length > 0,
      gate: false,
      ticked: diff.length > 0,
      needs,
    });
  }

  // A cut-short list of guests says nothing about the ones it did not reach.
  if (!incomplete.includes('guests')) {
    const claimed = new Set([...match.values()].map((g) => g.id));
    for (const g of designGuests) {
      if (claimed.has(g.id)) continue;
      rows.push({
        key: `gone:${g.id}`,
        kind: 'guest',
        state: 'gone',
        thing: g.name,
        sub: `${g.template ? 'template' : typeWord(g.type)} ${g.vmid ?? ''}`.trim(),
        says: 'not listed any more',
        design: designWords(g, nameOfDevice(g.host)),
        writes: true,
        gate: false,
        ticked: false,
        needs: via(g.host),
      });
    }
  }
  return rows;
}

const LABEL = 'read from Proxmox';

/** The ticked rows written as one undo step. Rows are worked out again against `doc`, so a row
 * that no longer applies is skipped; a row whose node row is not ticked is skipped with it. */
export function acceptProxmox(
  doc: Document,
  deviceId: string,
  reading: ProxmoxReading,
  keys: ReadonlySet<string>,
  opts?: Actor & { incomplete?: readonly string[] },
): Document {
  const from = doc.batches.length;
  const rows = reviewProxmox(doc, deviceId, reading, opts?.incomplete ?? []);
  const take = (r: ReviewRow) => r.writes && keys.has(r.key) && r.needs.every((k) => keys.has(k));
  const devices = nodeDevices(doc, deviceId, reading);

  // New nodes first: a box each, named for the node, in open spots on the canvas.
  let working = doc;
  const fresh = rows.filter((r) => r.kind === 'node' && r.state === 'new' && take(r));
  const spots = fresh.length > 0 ? openCanvasSpots(viewOf(doc, []), fresh.length) : [];
  fresh.forEach((r, i) => {
    const made = createFreeBox(working, { ...opts, hostname: r.thing, role: 'server', x: spots[i]!.x, y: spots[i]!.y });
    working = made.doc;
    devices.set(r.thing, made.deviceId);
  });

  const b = begin(working, opts);
  for (const n of reading.nodes) {
    const id = devices.get(n.name);
    if (!id) continue;
    for (const i of n.interfaces ?? []) {
      if (i.type !== 'bridge' && i.type !== 'OVSBridge') continue;
      const r = rows.find((x) => x.key === `bridge:${n.name}:${i.name}`);
      if (r && take(r)) writeBridge(b, id, bridgeFacts(n, i));
    }
  }
  const { designGuests, match } = matchGuests(doc, nodeDevices(doc, deviceId, reading), reading);
  const inDesign = new Set(designGuests.map((g) => g.id));
  for (const g of reading.guests) {
    const r = rows.find((x) => x.key === `guest:${g.vmid}`);
    const host = devices.get(g.node);
    if (!r || !take(r) || !host) continue;
    if (r.state === 'new') addGuest(b, host, guestFacts(g));
    else {
      const found = match.get(g.vmid);
      if (found) updateGuest(b, found.id, host, guestFacts(g));
    }
  }
  for (const r of rows) {
    if (r.state !== 'gone' || !keys.has(r.key)) continue;
    const id = r.key.slice('gone:'.length);
    if (inDesign.has(id)) removeGuest(b, id);
  }
  return foldIntoOneBatch(finish(b, LABEL), from, LABEL);
}
