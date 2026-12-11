// A load balancer's virtual addresses (ADR-0093 decision 5): each virtual server with its pool and the pool's
// members, for the device panel's "Virtual addresses" section on any device whose role is load_balancer. Add, edit
// and remove are one undo step each. A pasted virtual server belongs to its paste and is refused here, as a pasted
// route is (routes.ts). The trace reads the same nodes in the engine (crates/fathom-inventory/src/trace/lb.rs).

import { addEdge, addNode, begin, clearNodeField, finish, setNodeField, tombstone, type Build } from './freeform';
import { hostnameOf, isPasted } from './routes';
import {
  asNumber,
  asString,
  boolField,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  identifier,
  ipAddr,
  ipProtocol,
  l4Port,
  parseNodeId,
  token,
  type Document,
  type GraphNode,
} from './model';

interface Actor {
  actor?: string;
  now?: number;
}

export class LbRefusal extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'LbRefusal';
  }
}

export type LbProtocol = 'tcp' | 'udp' | 'any';
export type LbTranslation = 'none' | 'automap';

export interface MemberView {
  id: string;
  address: string;
  port: number | null;
}

export interface VirtualServerView {
  id: string;
  name: string;
  address: string;
  /** `null` is any port. */
  port: number | null;
  protocol: LbProtocol;
  enabled: boolean;
  /** `snat_pool` is read from a paste; the panel offers none and automap. */
  translation: LbTranslation | 'snat_pool';
  poolId: string | null;
  pool: string;
  members: MemberView[];
  /** Other virtual servers on the device that hand to the same pool, by name. */
  sharedWith: string[];
  pasted: boolean;
}

const live = (n: GraphNode | undefined): n is GraphNode => n !== undefined && n.absentSince === undefined;

const liveTargets = (doc: Document, from: string, kind: Parameters<typeof edgesOut>[2]) =>
  edgesOut(doc, from, kind).filter((e) => e.absentSince === undefined && live(findNode(doc, e.to)));

/** A port or protocol field: its canonical form is the decimal string (model.ts `l4Port`). */
function num(v: ReturnType<typeof fieldValue>): number | undefined {
  const n = asNumber(v) ?? (typeof v === 'string' && /^\d+$/.test(v) ? Number(v) : undefined);
  return n;
}

function protocolOf(n: number | undefined): LbProtocol {
  return n === 6 ? 'tcp' : n === 17 ? 'udp' : 'any';
}

function membersOf(doc: Document, poolId: string): MemberView[] {
  return liveTargets(doc, poolId, 'HasPoolMember')
    .map((e) => findNode(doc, e.to)!)
    .map((m) => ({ id: m.id, address: asString(fieldValue(m.fields, 'LbPoolMember.address')) ?? '?', port: num(fieldValue(m.fields, 'LbPoolMember.port')) ?? null }))
    .sort((a, b) => a.address.localeCompare(b.address, undefined, { numeric: true }) || (a.port ?? 0) - (b.port ?? 0));
}

/** The device's virtual servers, by address then port. */
export function virtualServersOf(doc: Document, deviceId: string): VirtualServerView[] {
  const rows = liveTargets(doc, deviceId, 'HasVirtualServer').map((e) => {
    const n = findNode(doc, e.to)!;
    const f = (k: string) => fieldValue(n.fields, `VirtualServer.${k}`);
    const poolId = liveTargets(doc, n.id, 'UsesPool')[0]?.to ?? null;
    const pool = poolId != null ? findNode(doc, poolId) : undefined;
    const t = asString(f('source_translation'));
    return {
      id: n.id,
      name: asString(f('name')) ?? 'unnamed',
      address: asString(f('destination')) ?? '?',
      port: num(f('port')) ?? null,
      protocol: protocolOf(num(f('protocol'))),
      enabled: f('enabled') !== false,
      translation: t === 'automap' || t === 'snat_pool' ? t : 'none',
      poolId,
      pool: pool != null ? (asString(fieldValue(pool.fields, 'LbPool.name')) ?? 'unnamed') : '',
      members: poolId != null ? membersOf(doc, poolId) : [],
      sharedWith: [] as string[],
      pasted: isPasted(doc, n),
    } satisfies VirtualServerView;
  });
  for (const r of rows) r.sharedWith = rows.filter((o) => o.id !== r.id && o.poolId != null && o.poolId === r.poolId).map((o) => o.name);
  return rows.sort((a, b) => a.address.localeCompare(b.address, undefined, { numeric: true }) || (a.port ?? 0) - (b.port ?? 0));
}

/** "443", or empty for any port. */
export function cleanPort(raw: string, what = 'The port'): number | null {
  const v = raw.trim();
  if (v === '' || v.toLowerCase() === 'any') return null;
  const n = Number(v);
  if (!/^\d{1,5}$/.test(v) || n < 1 || n > 65535) throw new LbRefusal(`${what} "${v}" is not a port. Write a number from 1 to 65535, or leave it empty for any port.`);
  return n;
}

function cleanAddress(raw: string, what: string): string {
  const v = raw.trim();
  try {
    return ipAddr(v) as string;
  } catch {
    throw new LbRefusal(v === '' ? `Give ${what}, like 10.1.1.10.` : `"${v}" is not an address. Write ${what} like 10.1.1.10.`);
  }
}

/** Pool members as a person types them: one per line or comma, `10.50.0.21:443` or `10.50.0.21`. */
export function parseMembers(text: string): { address: string; port: number | null }[] {
  const out: { address: string; port: number | null }[] = [];
  for (const raw of text.split(/[\n,]/)) {
    const v = raw.trim();
    if (v === '') continue;
    const m = /^([0-9.]+)(?::(\d+))?$/.exec(v);
    if (m == null) throw new LbRefusal(`"${v}" is not a member. Write each as an address, with a port if it differs: 10.50.0.21:443.`);
    const address = cleanAddress(m[1]!, 'a member address');
    const port = m[2] != null ? cleanPort(m[2], `The port of ${address}`) : null;
    if (out.some((o) => o.address === address && o.port === port)) throw new LbRefusal(`${v} is listed twice.`);
    out.push({ address, port });
  }
  return out;
}

export interface VirtualServerInput {
  name: string;
  address: string;
  /** A port, or empty for any. */
  port: string;
  protocol: LbProtocol;
  enabled: boolean;
  translation: LbTranslation;
  /** One member per line or comma. */
  members: string;
}

interface Clean {
  name: string;
  address: string;
  port: number | null;
  protocol: LbProtocol;
  enabled: boolean;
  translation: LbTranslation;
  members: { address: string; port: number | null }[];
}

function clean(doc: Document, deviceId: string, input: VirtualServerInput, self?: string): Clean {
  const name = input.name.trim();
  if (name === '') throw new LbRefusal('Give the virtual server a name, like web-443.');
  try {
    identifier(name);
  } catch {
    throw new LbRefusal(`"${name}" cannot be a name. Use letters, digits, dots, dashes or underscores.`);
  }
  const c: Clean = {
    name,
    address: cleanAddress(input.address, 'the virtual address'),
    port: cleanPort(input.port),
    protocol: input.protocol,
    enabled: input.enabled,
    translation: input.translation,
    members: parseMembers(input.members),
  };
  const others = virtualServersOf(doc, deviceId).filter((v) => v.id !== self);
  if (others.some((v) => v.name === c.name)) throw new LbRefusal(`${hostnameOf(doc, deviceId)} already has a virtual server named ${c.name}.`);
  const same = others.find((v) => v.address === c.address && v.port === c.port && v.protocol === c.protocol);
  if (same != null) throw new LbRefusal(`${same.name} already takes ${c.address}${c.port != null ? ` port ${c.port}` : ''} on ${hostnameOf(doc, deviceId)}.`);
  return c;
}

function writeFields(b: Build, id: string, c: Clean): void {
  setNodeField(b, id, 'VirtualServer.name', identifier(c.name));
  setNodeField(b, id, 'VirtualServer.destination', ipAddr(c.address));
  if (c.port != null) setNodeField(b, id, 'VirtualServer.port', l4Port(c.port));
  else clearNodeField(b, id, 'VirtualServer.port');
  if (c.protocol !== 'any') setNodeField(b, id, 'VirtualServer.protocol', ipProtocol(c.protocol === 'tcp' ? 6 : 17));
  else clearNodeField(b, id, 'VirtualServer.protocol');
  setNodeField(b, id, 'VirtualServer.enabled', boolField(c.enabled));
  setNodeField(b, id, 'VirtualServer.source_translation', token(c.translation));
}

function addMembers(b: Build, poolId: string, members: Clean['members']): void {
  for (const m of members) {
    const id = addNode(b, 'LbPoolMember', m.port != null ? { 'LbPoolMember.address': ipAddr(m.address), 'LbPoolMember.port': l4Port(m.port) } : { 'LbPoolMember.address': ipAddr(m.address) });
    addEdge(b, 'HasPoolMember', poolId, id);
  }
}

function device(doc: Document, deviceId: string): void {
  if (!live(findNode(doc, deviceId)) || parseNodeId(deviceId).kind !== 'Device') throw new LbRefusal('That device is not in the design any more.');
}

/** Adds a virtual server and its pool, named after it, with the members typed. One undo step. */
export function addVirtualServer(doc: Document, deviceId: string, input: VirtualServerInput, opts?: Actor): { doc: Document; id: string } {
  device(doc, deviceId);
  const c = clean(doc, deviceId, input);
  const b = begin(doc, opts);
  const id = addNode(b, 'VirtualServer', {});
  writeFields(b, id, c);
  addEdge(b, 'HasVirtualServer', deviceId, id);
  const pool = addNode(b, 'LbPool', { 'LbPool.name': identifier(c.name) });
  addEdge(b, 'HasLbPool', deviceId, pool);
  addEdge(b, 'UsesPool', id, pool);
  addMembers(b, pool, c.members);
  return { doc: finish(b, 'add virtual address'), id };
}

function owned(doc: Document, vsId: string): { n: GraphNode; deviceId: string } {
  const n = findNode(doc, vsId);
  if (!live(n) || parseNodeId(vsId).kind !== 'VirtualServer') throw new LbRefusal('That virtual address is not in the design any more.');
  if (isPasted(doc, n)) throw new LbRefusal('That virtual address came from a pasted config. Paste the config again to change it.');
  const deviceId = edgesIn(doc, vsId, 'HasVirtualServer').find((e) => e.absentSince === undefined)?.from;
  if (deviceId == null) throw new LbRefusal('That virtual address belongs to no device.');
  return { n, deviceId };
}

/** Changes a virtual server and its pool's members (a shared pool changes for every virtual server using it). One undo step. */
export function editVirtualServer(doc: Document, vsId: string, input: VirtualServerInput, opts?: Actor): Document {
  const { deviceId } = owned(doc, vsId);
  const c = clean(doc, deviceId, input, vsId);
  const b = begin(doc, opts);
  writeFields(b, vsId, c);
  let pool = liveTargets(doc, vsId, 'UsesPool')[0]?.to;
  if (pool == null) {
    pool = addNode(b, 'LbPool', { 'LbPool.name': identifier(c.name) });
    addEdge(b, 'HasLbPool', deviceId, pool);
    addEdge(b, 'UsesPool', vsId, pool);
  }
  const have = membersOf(doc, pool);
  const key = (m: { address: string; port: number | null }) => `${m.address}|${m.port ?? ''}`;
  const want = new Set(c.members.map(key));
  const gone = have.filter((m) => !want.has(key(m)));
  const goneEdges = gone.flatMap((m) => edgesIn(doc, m.id, 'HasPoolMember').filter((e) => e.absentSince === undefined).map((e) => e.id));
  if (gone.length > 0) tombstone(b, new Set(gone.map((m) => m.id)), new Set(goneEdges));
  const kept = new Set(have.map(key));
  addMembers(b, pool, c.members.filter((m) => !kept.has(key(m))));
  return finish(b, 'edit virtual address');
}

/** Removes a virtual server, and its pool with its members when no other virtual server uses the pool. One undo step. */
export function removeVirtualServer(doc: Document, vsId: string, opts?: Actor): Document {
  owned(doc, vsId);
  const nodes = new Set([vsId]);
  const edges = new Set<string>();
  const add = (list: { id: string; absentSince?: number }[]) => list.filter((e) => e.absentSince === undefined).forEach((e) => edges.add(e.id));
  add(edgesIn(doc, vsId, 'HasVirtualServer'));
  add(edgesOut(doc, vsId, 'UsesPool'));
  add(edgesOut(doc, vsId, 'SnatFrom'));
  for (const pool of liveTargets(doc, vsId, 'UsesPool').map((e) => e.to)) {
    const users = edgesIn(doc, pool, 'UsesPool').filter((e) => e.absentSince === undefined && e.from !== vsId);
    if (users.length > 0) continue;
    nodes.add(pool);
    add(edgesIn(doc, pool, 'HasLbPool'));
    for (const m of liveTargets(doc, pool, 'HasPoolMember')) {
      nodes.add(m.to);
      edges.add(m.id);
    }
  }
  const b = begin(doc, opts);
  tombstone(b, nodes, edges);
  return finish(b, 'remove virtual address');
}

/** "10.1.1.10 port 443 (TCP)", the words the trace uses. */
export function addressWords(v: Pick<VirtualServerView, 'address' | 'port' | 'protocol'>): string {
  return `${v.address} ${v.port != null ? `port ${v.port}` : 'any port'}${v.protocol !== 'any' ? ` (${v.protocol.toUpperCase()})` : ''}`;
}
