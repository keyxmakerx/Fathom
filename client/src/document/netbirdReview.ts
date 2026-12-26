// What a NetBird reading says against what the design says (ADR-0114 §7). Pure, no React. One row per peer,
// group, resource, policy rule and service: Match, New, Differs, Gone, or Unmatched (never guessed). A row is a
// suggestion: nothing is written until Accept, and then as one undo step. "Gone" (something the design holds that
// NetBird no longer lists) is never ticked for you.
//
// Matching, strongest first, the first that gives exactly one answer:
//  - a peer to a drawn device: the peer id stored on a VPN member, then the peer's VPN address against a member's,
//    then its hostname against exactly one device's, whole and case-folded. MAC, serial and location are never read.
//  - groups, resources, policies and services: by name (a service by its domain) inside this network. Two with one
//    name are both Unmatched.
//
// What NetBird can say and the design has no word for is counted by the reader and shown, never guessed: rules that
// are not accept, protocols beyond all/tcp/udp/icmp, rules from a resource, and (here) a rule that goes straight to
// one resource, since the design's policies run between groups.

import { foldIntoOneBatch } from './bulk';
import type { Document } from './model';
import {
  addGroup,
  addPolicy,
  addResource,
  addService,
  cleanDomain,
  cleanResourceAddress,
  readNetBird,
  removeNetBirdItem,
  setGroupMember,
  setPolicy,
  setResource,
  setRoutingPeer,
  setService,
  setServiceTarget,
  type NbGroup,
  type NbPolicy,
  type NbResource,
  type NbService,
  type NetBirdView,
  type PolicyProtocol,
  type ServiceMode,
} from './netbird';
import { overlayById, removeMember, setMember, type OverlayMemberView } from './overlays';
import { parseNodeId } from './model';

interface Opts {
  actor?: string;
  now?: number;
}

// ---------------------------------------------------------------------------
// The reading, as the reader wrote it (helpers/reader/src/netbird.rs)

export interface RPeer {
  id: string;
  name: string | null;
  hostname: string | null;
  ip: string | null;
  groups: string[];
}
export interface RGroup {
  id: string | null;
  name: string;
  peers: string[];
  resources: string[];
}
export interface RRule {
  enabled: boolean;
  bidirectional: boolean;
  protocol: PolicyProtocol;
  ports: string[];
  portRanges: [number, number][];
  sources: string[];
  destinations: string[];
  destinationResource: string | null;
}
export interface RPolicy {
  name: string;
  enabled: boolean;
  rules: RRule[];
}
export interface RResource {
  id: string;
  name: string | null;
  type: string;
  address: string | null;
  enabled: boolean;
  groups: string[];
  /** The network it is in. */
  network: string;
}
export interface RRouter {
  peer: string | null;
  peerGroups: string[];
  metric: number | null;
  masquerade: boolean;
  enabled: boolean;
  network: string;
}
export interface RTarget {
  id: string | null;
  type: string;
  host: string | null;
  port: number | null;
  enabled: boolean;
}
export interface RService {
  domain: string;
  mode: ServiceMode | 'other';
  enabled: boolean;
  ssoOn: boolean;
  passwordOn: boolean;
  pinOn: boolean;
  linkOn: boolean;
  headerOn: boolean;
  restrictedOn: boolean;
  targets: RTarget[];
}
export interface NetBirdReading {
  peers: RPeer[];
  groups: RGroup[];
  policies: RPolicy[];
  resources: RResource[];
  routers: RRouter[];
  services: RService[];
  routes: number | null;
}

type Obj = Record<string, unknown>;
const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);
const strOr = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null);
const strs = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string' && x !== '') : []);
const list = (v: unknown): Obj[] => (Array.isArray(v) ? v.filter(isObj) : []);
const MODES: readonly string[] = ['http', 'tcp', 'udp', 'tls'];
const PROTOCOLS: readonly string[] = ['all', 'tcp', 'udp', 'icmp'];

/** The reading, or `null` when it is not one the reader writes. */
export function readNetBirdReading(raw: unknown): NetBirdReading | null {
  if (!isObj(raw) || !Array.isArray(raw.peers) || !Array.isArray(raw.groups) || !Array.isArray(raw.policies) || !Array.isArray(raw.networks) || !Array.isArray(raw.services)) return null;
  const peers: RPeer[] = [];
  for (const p of list(raw.peers)) {
    const id = strOr(p.id);
    if (id === null || peers.some((x) => x.id === id)) continue;
    peers.push({ id, name: strOr(p.name), hostname: strOr(p.hostname), ip: strOr(p.ip), groups: strs(p.groups) });
  }
  const groups: RGroup[] = [];
  for (const g of list(raw.groups)) {
    const name = strOr(g.name);
    if (name !== null) groups.push({ id: strOr(g.id), name, peers: strs(g.peers), resources: strs(g.resources) });
  }
  const policies: RPolicy[] = [];
  for (const p of list(raw.policies)) {
    const name = strOr(p.name);
    if (name === null) continue;
    const rules: RRule[] = list(p.rules).map((r) => ({
      enabled: r.enabled === true,
      bidirectional: r.bidirectional === true,
      protocol: (PROTOCOLS.includes(String(r.protocol)) ? r.protocol : 'all') as PolicyProtocol,
      ports: strs(r.ports),
      portRanges: (Array.isArray(r.portRanges) ? r.portRanges : []).flatMap((x): [number, number][] =>
        Array.isArray(x) && typeof x[0] === 'number' && typeof x[1] === 'number' ? [[x[0], x[1]]] : [],
      ),
      sources: strs(r.sources),
      destinations: strs(r.destinations),
      destinationResource: strOr(r.destinationResource),
    }));
    policies.push({ name, enabled: p.enabled === true, rules });
  }
  const resources: RResource[] = [];
  const routers: RRouter[] = [];
  for (const n of list(raw.networks)) {
    const network = strOr(n.name) ?? strOr(n.id) ?? '';
    for (const r of list(n.resources)) {
      const id = strOr(r.id);
      if (id !== null) resources.push({ id, name: strOr(r.name), type: strOr(r.type) ?? 'other', address: strOr(r.address), enabled: r.enabled === true, groups: strs(r.groups), network });
    }
    for (const r of list(n.routers)) {
      routers.push({
        peer: strOr(r.peer),
        peerGroups: strs(r.peerGroups),
        metric: typeof r.metric === 'number' && Number.isInteger(r.metric) ? r.metric : null,
        masquerade: r.masquerade === true,
        enabled: r.enabled === true,
        network,
      });
    }
  }
  const services: RService[] = [];
  for (const s of list(raw.services)) {
    const domain = strOr(s.domain);
    if (domain === null) continue;
    services.push({
      domain,
      mode: (MODES.includes(String(s.mode)) ? s.mode : 'other') as ServiceMode | 'other',
      enabled: s.enabled === true,
      ssoOn: s.ssoOn === true,
      passwordOn: s.passwordOn === true,
      pinOn: s.pinOn === true,
      linkOn: s.linkOn === true,
      headerOn: s.headerOn === true,
      restrictedOn: s.restrictedOn === true,
      targets: list(s.targets).map((t) => ({
        id: strOr(t.id),
        type: strOr(t.type) ?? 'other',
        host: strOr(t.host),
        port: typeof t.port === 'number' && Number.isInteger(t.port) ? t.port : null,
        enabled: t.enabled === true,
      })),
    });
  }
  return { peers, groups, policies, resources, routers, services, routes: Array.isArray(raw.routes) ? raw.routes.length : null };
}

// ---------------------------------------------------------------------------
// Rows

export type RowState = 'match' | 'new' | 'differ' | 'gone' | 'unmatched';

export interface ReviewRow {
  key: string;
  kind: 'peer' | 'group' | 'resource' | 'policy' | 'service';
  state: RowState;
  thing: string;
  sub: string;
  says: string;
  design: string;
  /** Whether accepting it writes anything. A Match or Unmatched row writes nothing. */
  writes: boolean;
  /** Ticked when the review opens. Never for Gone, and never for a row that removes something. */
  ticked: boolean;
  /** The rows this one waits on: a policy that names a group the design does not have yet. */
  needs: string[];
}

interface Plan {
  rows: ReviewRow[];
  /** What each writing row does, applied in order to the document as it then stands. */
  apply: Map<string, (doc: Document, o: Opts) => Document>;
}

const fold = (s: string): string => s.trim().toLowerCase();
const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;
const sameSet = (a: readonly string[], b: readonly string[]): boolean => a.length === b.length && a.every((x) => b.includes(x));

interface DeviceFact {
  id: string;
  hostname: string;
}

function devicesOf(doc: Document): DeviceFact[] {
  const out: DeviceFact[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    const h = n.fields['Device.hostname'];
    if (h?.presence === 'set' && typeof h.value === 'string' && h.value !== '') out.push({ id: n.id, hostname: h.value });
  }
  return out;
}

/** The drawn device a peer is, or `null`. Never a guess: more than one answer is no answer. */
export function matchPeer(peer: RPeer, members: readonly OverlayMemberView[], devices: readonly DeviceFact[]): string | null {
  const byId = members.filter((m) => m.peerId === peer.id);
  if (byId.length === 1) return byId[0]!.deviceId;
  if (byId.length > 1) return null;
  if (peer.ip !== null) {
    const byIp = members.filter((m) => m.address === peer.ip);
    if (byIp.length === 1) return byIp[0]!.deviceId;
    if (byIp.length > 1) return null;
  }
  const name = peer.hostname ?? peer.name;
  if (name !== null) {
    const byName = devices.filter((d) => fold(d.hostname) === fold(name));
    if (byName.length === 1) return byName[0]!.id;
  }
  return null;
}

/** Names that appear more than once, so none of them can be matched. */
function dupes(names: readonly string[]): Set<string> {
  const seen = new Set<string>();
  const out = new Set<string>();
  for (const n of names) {
    const f = fold(n);
    if (seen.has(f)) out.add(f);
    seen.add(f);
  }
  return out;
}

function portsOf(rule: RRule): string[] {
  return [...rule.ports, ...rule.portRanges.map(([a, b]) => (a === b ? String(a) : `${a}-${b}`))].map((p) => p.trim()).filter((p) => p !== '');
}
const portsText = (ports: readonly string[]): string => ports.join('\n');
const designPorts = (p: NbPolicy): string[] => p.ports.split('\n').map((x) => x.trim()).filter((x) => x !== '');

function groupByName(view: NetBirdView, name: string): NbGroup | undefined {
  const m = view.groups.filter((g) => fold(g.name) === fold(name));
  return m.length === 1 ? m[0] : undefined;
}
function resourceByName(view: NetBirdView, name: string): NbResource | undefined {
  const m = view.resources.filter((r) => fold(r.name) === fold(name));
  return m.length === 1 ? m[0] : undefined;
}

const clip = (s: string): string => (s.length > 64 ? s.slice(0, 64) : s);

/** The rows for a reading against the open design's NetBird network. */
function plan(doc: Document, overlayId: string, rd: NetBirdReading, incomplete: readonly string[]): Plan {
  const rows: ReviewRow[] = [];
  const apply = new Map<string, (doc: Document, o: Opts) => Document>();
  const overlay = overlayById(doc, overlayId);
  if (!overlay) return { rows, apply };
  const view = readNetBird(doc, overlayId);
  const devices = devicesOf(doc);
  const members = overlay.members;
  const add = (r: ReviewRow, fn?: (d: Document, o: Opts) => Document) => {
    rows.push(r);
    if (fn) apply.set(r.key, fn);
  };
  const deviceOfPeer = new Map<string, string | null>();
  for (const p of rd.peers) deviceOfPeer.set(p.id, matchPeer(p, members, devices));
  const peerName = (p: RPeer) => p.hostname ?? p.name ?? p.id;
  const hostOf = (id: string) => devices.find((d) => d.id === id)?.hostname ?? 'a device';

  // --- Peers ---------------------------------------------------------------
  const peerDupes = dupes(rd.peers.map(peerName));
  for (const p of rd.peers) {
    const key = `peer:${p.id}`;
    const thing = peerName(p);
    const sub = p.ip ?? '';
    const says = `${p.ip ?? 'no address'}${p.groups.length > 0 ? ` · in ${p.groups.join(', ')}` : ''}`;
    const dev = deviceOfPeer.get(p.id) ?? null;
    if (dev === null) {
      const why = peerDupes.has(fold(thing)) ? 'Two peers share this name, so neither is matched.' : 'No drawn device matches by id, address or whole hostname.';
      add({ key, kind: 'peer', state: 'unmatched', thing, sub, says, design: why, writes: false, ticked: false, needs: [] });
      continue;
    }
    const m = members.find((x) => x.deviceId === dev);
    // A peer with no address leaves the member's stored address alone.
    const patch = p.ip === null ? { peerId: p.id } : { address: p.ip, peerId: p.id };
    if (!m) {
      add({ key, kind: 'peer', state: 'new', thing, sub, says, design: `${hostOf(dev)} is drawn but not on this VPN`, writes: true, ticked: true, needs: [] }, (d, o) => setMember(d, overlayId, dev, patch, o));
    } else if (m.peerId !== p.id || (p.ip !== null && m.address !== p.ip)) {
      add({ key, kind: 'peer', state: 'differ', thing, sub, says, design: `${hostOf(dev)} · ${m.address ?? 'no address'}${m.peerId === null ? ', peer id not stored' : ''}`, writes: true, ticked: true, needs: [] }, (d, o) => setMember(d, overlayId, dev, patch, o));
    } else {
      add({ key, kind: 'peer', state: 'match', thing, sub, says, design: hostOf(dev), writes: false, ticked: false, needs: [] });
    }
  }
  const listedPeers = new Set(rd.peers.map((p) => p.id));
  for (const m of members) {
    if (m.peerId !== null && !listedPeers.has(m.peerId)) {
      add({ key: `gone:peer:${m.deviceId}`, kind: 'peer', state: 'gone', thing: m.hostname || 'unnamed device', sub: m.address ?? '', says: 'Not listed by NetBird any more', design: 'On this VPN', writes: true, ticked: false, needs: [] }, (d, o) => removeMember(d, overlayId, m.deviceId, o));
    }
  }

  // --- Groups --------------------------------------------------------------
  const groupDupes = dupes(rd.groups.map((g) => g.name));
  const resName = (id: string) => rd.resources.find((r) => r.id === id)?.name ?? null;
  for (const g of rd.groups) {
    const key = `group:${fold(g.name)}`;
    if (groupDupes.has(fold(g.name))) {
      add({ key, kind: 'group', state: 'unmatched', thing: g.name, sub: '', says: 'Two groups share this name', design: 'Not matched', writes: false, ticked: false, needs: [] });
      continue;
    }
    const wantDevices = g.peers.map((id) => deviceOfPeer.get(id) ?? null).filter((x): x is string => x !== null);
    const says = `${plural(g.peers.length, 'peer')}, ${plural(g.resources.length, 'resource')}`;
    const have = view.groups.filter((x) => fold(x.name) === fold(g.name));
    const link = (d: Document, o: Opts, groupId: string): Document => {
      let next = d;
      for (const dev of wantDevices) next = setGroupMember(next, groupId, dev, true, o);
      const v = readNetBird(next, overlayId);
      for (const rid of g.resources) {
        const n = resName(rid);
        const r = n === null ? undefined : resourceByName(v, n);
        if (r) next = setGroupMember(next, groupId, r.id, true, o);
      }
      return next;
    };
    if (have.length === 0) {
      add({ key, kind: 'group', state: 'new', thing: g.name, sub: '', says, design: 'Not in the design', writes: true, ticked: true, needs: [] }, (d, o) => {
        const made = addGroup(d, overlayId, clip(g.name), o);
        return link(made.doc, o, made.id);
      });
    } else if (have.length === 1) {
      const mine = have[0]!;
      const missing = wantDevices.filter((x) => !mine.memberIds.includes(x));
      if (missing.length === 0) {
        add({ key, kind: 'group', state: 'match', thing: g.name, sub: '', says, design: plural(mine.memberIds.length, 'member'), writes: false, ticked: false, needs: [] });
      } else {
        add({ key, kind: 'group', state: 'differ', thing: g.name, sub: '', says, design: `${plural(mine.memberIds.length, 'member')}, ${missing.length} to add`, writes: true, ticked: true, needs: [] }, (d, o) => {
          const now = groupByName(readNetBird(d, overlayId), g.name);
          return now ? link(d, o, now.id) : d;
        });
      }
    } else {
      add({ key, kind: 'group', state: 'unmatched', thing: g.name, sub: '', says, design: 'Two groups in the design share this name', writes: false, ticked: false, needs: [] });
    }
  }
  const readGroups = new Set(rd.groups.map((g) => fold(g.name)));
  for (const g of view.groups) {
    if (!readGroups.has(fold(g.name))) {
      add({ key: `gone:group:${g.id}`, kind: 'group', state: 'gone', thing: g.name, sub: '', says: 'Not listed by NetBird any more', design: plural(g.memberIds.length, 'member'), writes: true, ticked: false, needs: [] }, (d, o) => removeNetBirdItem(d, g.id, o));
    }
  }

  // --- Resources (with the routing peers of their network) -------------------
  const resDupes = dupes(rd.resources.map((r) => r.name ?? r.id));
  const routersFor = (r: RResource): string[] => {
    const out = new Set<string>();
    for (const rt of rd.routers.filter((x) => x.network === r.network && x.enabled)) {
      if (rt.peer !== null) out.add(rt.peer);
      for (const gn of rt.peerGroups) for (const pid of rd.groups.find((x) => x.id === gn)?.peers ?? []) out.add(pid);
    }
    return [...out];
  };
  for (const r of rd.resources) {
    const name = r.name ?? r.id;
    const key = `resource:${fold(name)}`;
    let address: string | null = null;
    try {
      address = r.address === null ? null : cleanResourceAddress(r.address);
    } catch {
      address = null;
    }
    const says = `${r.address ?? 'no address'} · ${r.network}${r.enabled ? '' : ' · off in NetBird'}`;
    if (resDupes.has(fold(name))) {
      add({ key, kind: 'resource', state: 'unmatched', thing: name, sub: '', says, design: 'Two resources share this name', writes: false, ticked: false, needs: [] });
      continue;
    }
    if (address === null) {
      add({ key, kind: 'resource', state: 'unmatched', thing: name, sub: '', says, design: 'The address is not one the design holds (an IPv4 address, range or domain)', writes: false, ticked: false, needs: [] });
      continue;
    }
    const routingDevices = routersFor(r).map((pid) => deviceOfPeer.get(pid) ?? null).filter((x): x is string => x !== null);
    const metricOf = (dev: string): number | null => {
      const pid = [...deviceOfPeer.entries()].find(([, v]) => v === dev)?.[0];
      const rt = rd.routers.find((x) => x.network === r.network && x.enabled && (x.peer === pid || x.peerGroups.some((gn) => rd.groups.find((g) => g.id === gn)?.peers.includes(pid ?? ''))));
      return rt?.metric ?? null;
    };
    const masqOf = (dev: string): boolean | null => {
      const pid = [...deviceOfPeer.entries()].find(([, v]) => v === dev)?.[0];
      const rt = rd.routers.find((x) => x.network === r.network && x.enabled && (x.peer === pid || x.peerGroups.some((gn) => rd.groups.find((g) => g.id === gn)?.peers.includes(pid ?? ''))));
      return rt === undefined ? null : rt.masquerade;
    };
    const finish = (d: Document, o: Opts, id: string): Document => {
      let next = d;
      for (const dev of routingDevices) next = setRoutingPeer(next, id, dev, { metric: metricOf(dev), masquerade: masqOf(dev) }, o);
      for (const gname of r.groups) {
        const g = groupByName(readNetBird(next, overlayId), gname);
        if (g) next = setGroupMember(next, g.id, id, true, o);
      }
      return next;
    };
    const have = view.resources.filter((x) => fold(x.name) === fold(name));
    if (have.length === 0) {
      add({ key, kind: 'resource', state: 'new', thing: name, sub: '', says, design: 'Not in the design', writes: true, ticked: true, needs: [] }, (d, o) => {
        const made = addResource(d, overlayId, { name: clip(name), address }, o);
        return finish(made.doc, o, made.id);
      });
    } else if (have.length === 1) {
      const mine = have[0]!;
      const missingPeers = routingDevices.filter((dev) => !mine.peers.some((p) => p.deviceId === dev));
      const missingGroups = r.groups.filter((gn) => {
        const g = groupByName(view, gn);
        return g !== undefined && !g.memberIds.includes(mine.id);
      });
      if (mine.address === address && missingPeers.length === 0 && missingGroups.length === 0) {
        add({ key, kind: 'resource', state: 'match', thing: name, sub: '', says, design: mine.address, writes: false, ticked: false, needs: [] });
      } else {
        const bits = [mine.address !== address ? `address ${mine.address}` : '', missingPeers.length > 0 ? `${plural(missingPeers.length, 'routing peer')} to add` : '', missingGroups.length > 0 ? `${plural(missingGroups.length, 'group')} to join` : ''].filter((x) => x !== '');
        add({ key, kind: 'resource', state: 'differ', thing: name, sub: '', says, design: bits.join(' · '), writes: true, ticked: true, needs: [] }, (d, o) => {
          const now = resourceByName(readNetBird(d, overlayId), name);
          if (!now) return d;
          const next = now.address === address ? d : setResource(d, now.id, { address }, o);
          return finish(next, o, now.id);
        });
      }
    } else {
      add({ key, kind: 'resource', state: 'unmatched', thing: name, sub: '', says, design: 'Two resources in the design share this name', writes: false, ticked: false, needs: [] });
    }
  }
  if (!incomplete.includes('networks') && !incomplete.some((w) => w.startsWith('resources'))) {
    const readRes = new Set(rd.resources.map((r) => fold(r.name ?? r.id)));
    for (const r of view.resources) {
      if (!readRes.has(fold(r.name))) {
        add({ key: `gone:resource:${r.id}`, kind: 'resource', state: 'gone', thing: r.name, sub: '', says: 'Not listed by NetBird any more', design: r.address, writes: true, ticked: false, needs: [] }, (d, o) => removeNetBirdItem(d, r.id, o));
      }
    }
  }

  // --- Policies (one row per rule the design can hold) ---------------------
  const designPolicyName = (p: RPolicy, i: number): string => clip(p.rules.length > 1 ? `${p.name} · ${i + 1}` : p.name);
  const seenPolicy = new Set<string>();
  // Two rules that would be drawn under one name are never guessed between: neither is written.
  const policyDupes = dupes(rd.policies.flatMap((p) => p.rules.map((_, i) => designPolicyName(p, i))));
  let policyNo = 0;
  for (const p of rd.policies) {
    policyNo += 1;
    const pn = policyNo;
    p.rules.forEach((rule, i) => {
      const name = designPolicyName(p, i);
      const dupe = policyDupes.has(fold(name));
      const key = dupe ? `policy:${fold(name)}#${pn}:${i}` : `policy:${fold(name)}`;
      seenPolicy.add(fold(name));
      const ports = portsOf(rule);
      const says = `${rule.protocol}${ports.length > 0 ? ` ${ports.join(', ')}` : ''} · ${rule.sources.join(', ') || 'no source'} → ${rule.destinations.join(', ') || 'no destination'}${rule.bidirectional ? ' · both ways' : ''}`;
      if (dupe) {
        add({ key, kind: 'policy', state: 'unmatched', thing: name, sub: '', says, design: 'Two NetBird policies share this name, so neither is written', writes: false, ticked: false, needs: [] });
        return;
      }
      const have = view.policies.filter((x) => fold(x.name) === fold(name));
      const off = !p.enabled || !rule.enabled;
      if (rule.destinationResource !== null) {
        add({ key, kind: 'policy', state: 'unmatched', thing: name, sub: '', says, design: 'Goes straight to one resource; the design’s policies run between groups', writes: false, ticked: false, needs: [] });
        return;
      }
      if (off) {
        if (have.length === 1) {
          const mine = have[0]!;
          add({ key, kind: 'policy', state: 'differ', thing: name, sub: '', says: `${says} · off in NetBird`, design: 'On in the design; a policy that is off lets nothing through', writes: true, ticked: false, needs: [] }, (d, o) => {
            const now = readNetBird(d, overlayId).policies.find((x) => x.id === mine.id);
            return now ? removeNetBirdItem(d, now.id, o) : d;
          });
        } else {
          add({ key, kind: 'policy', state: 'unmatched', thing: name, sub: '', says: `${says} · off in NetBird`, design: 'Off, so not drawn', writes: false, ticked: false, needs: [] });
        }
        return;
      }
      const needs = [...rule.sources, ...rule.destinations].filter((g) => groupByName(view, g) === undefined && rd.groups.some((x) => fold(x.name) === fold(g))).map((g) => `group:${fold(g)}`);
      const ids = (d: Document, names: readonly string[]): string[] => {
        const v = readNetBird(d, overlayId);
        return names.map((n) => groupByName(v, n)?.id).filter((x): x is string => x !== undefined);
      };
      const input = (d: Document) => ({ name, protocol: rule.protocol, ports: portsText(ports), bidirectional: rule.bidirectional, fromIds: ids(d, rule.sources), toIds: ids(d, rule.destinations) });
      if (have.length === 0) {
        add({ key, kind: 'policy', state: 'new', thing: name, sub: '', says, design: 'Not in the design', writes: true, ticked: true, needs }, (d, o) => addPolicy(d, overlayId, input(d), o).doc);
      } else if (have.length === 1) {
        const mine = have[0]!;
        const fromNames = mine.fromIds.map((id) => view.groups.find((g) => g.id === id)?.name ?? '');
        const toNames = mine.toIds.map((id) => view.groups.find((g) => g.id === id)?.name ?? '');
        const same =
          mine.protocol === rule.protocol &&
          sameSet(designPorts(mine), ports) &&
          mine.bidirectional === rule.bidirectional &&
          sameSet(fromNames.map(fold), rule.sources.map(fold)) &&
          sameSet(toNames.map(fold), rule.destinations.map(fold));
        if (same) add({ key, kind: 'policy', state: 'match', thing: name, sub: '', says, design: 'The same', writes: false, ticked: false, needs: [] });
        else {
          add({ key, kind: 'policy', state: 'differ', thing: name, sub: '', says, design: `${mine.protocol}${mine.ports ? ` ${designPorts(mine).join(', ')}` : ''} · ${fromNames.join(', ') || 'no source'} → ${toNames.join(', ') || 'no destination'}${mine.bidirectional ? ' · both ways' : ''}`, writes: true, ticked: true, needs }, (d, o) => {
            const now = readNetBird(d, overlayId).policies.find((x) => x.id === mine.id);
            if (!now) return d;
            const { name: _n, ...patch } = input(d);
            return setPolicy(d, now.id, patch, o);
          });
        }
      } else {
        add({ key, kind: 'policy', state: 'unmatched', thing: name, sub: '', says, design: 'Two policies in the design share this name', writes: false, ticked: false, needs: [] });
      }
    });
  }
  for (const p of view.policies) {
    if (!seenPolicy.has(fold(p.name)) && !rows.some((r) => r.kind === 'policy' && r.key === `policy:${fold(p.name)}`)) {
      add({ key: `gone:policy:${p.id}`, kind: 'policy', state: 'gone', thing: p.name, sub: '', says: 'Not listed by NetBird any more', design: `${p.protocol}${p.ports ? ` ${designPorts(p).join(', ')}` : ''}`, writes: true, ticked: false, needs: [] }, (d, o) => removeNetBirdItem(d, p.id, o));
    }
  }

  // --- Services -------------------------------------------------------------
  const svcDupes = dupes(rd.services.map((s) => s.domain));
  const targetsOf = (d: Document, s: RService): { id: string; port: number | null }[] => {
    const v = readNetBird(d, overlayId);
    const out: { id: string; port: number | null }[] = [];
    for (const t of s.targets) {
      if (!t.enabled || t.id === null) continue;
      const dev = deviceOfPeer.get(t.id) ?? null;
      if (dev !== null) {
        out.push({ id: dev, port: t.port });
        continue;
      }
      const rn = rd.resources.find((r) => r.id === t.id)?.name;
      const res = rn == null ? undefined : resourceByName(v, rn);
      if (res) out.push({ id: res.id, port: t.port });
    }
    return out;
  };
  for (const s of rd.services) {
    const key = `service:${fold(s.domain)}`;
    const on = [s.ssoOn && 'SSO', s.passwordOn && 'password', s.pinOn && 'PIN', s.linkOn && 'link', s.headerOn && 'header', s.restrictedOn && 'restricted'].filter((x): x is string => typeof x === 'string');
    const says = `${s.mode} · ${on.length > 0 ? on.join(', ') : 'no sign-in'}${s.enabled ? '' : ' · off in NetBird'}`;
    if (svcDupes.has(fold(s.domain))) {
      add({ key, kind: 'service', state: 'unmatched', thing: s.domain, sub: '', says, design: 'Two services share this domain', writes: false, ticked: false, needs: [] });
      continue;
    }
    let domain: string;
    try {
      domain = cleanDomain(s.domain);
    } catch {
      add({ key, kind: 'service', state: 'unmatched', thing: s.domain, sub: '', says, design: 'Not a domain the design holds', writes: false, ticked: false, needs: [] });
      continue;
    }
    const mode: ServiceMode = s.mode === 'other' ? 'http' : s.mode;
    const flags = { sso: s.ssoOn, password: s.passwordOn, pin: s.pinOn, link: s.linkOn, header: s.headerOn, restricted: s.restrictedOn };
    const have = view.services.filter((x) => x.domain === domain);
    if (!s.enabled) {
      if (have.length === 1) {
        const mine = have[0]!;
        add({ key, kind: 'service', state: 'differ', thing: s.domain, sub: '', says, design: 'In the design; a service that is off publishes nothing', writes: true, ticked: false, needs: [] }, (d, o) => {
          const now = readNetBird(d, overlayId).services.find((x) => x.id === mine.id);
          return now ? removeNetBirdItem(d, now.id, o) : d;
        });
      } else {
        add({ key, kind: 'service', state: 'unmatched', thing: s.domain, sub: '', says, design: 'Off, so not drawn', writes: false, ticked: false, needs: [] });
      }
      continue;
    }
    const wire = (d: Document, o: Opts, id: string): Document => {
      let next = d;
      for (const t of targetsOf(d, s)) next = setServiceTarget(next, id, t.id, t.port, o);
      return next;
    };
    if (have.length === 0) {
      add({ key, kind: 'service', state: 'new', thing: s.domain, sub: '', says, design: 'Not in the design', writes: true, ticked: true, needs: [] }, (d, o) => {
        const made = addService(d, overlayId, { name: clip(domain), domain, mode, ...flags }, o);
        return wire(made.doc, o, made.id);
      });
    } else if (have.length === 1) {
      const mine: NbService = have[0]!;
      const sameFlags = mine.sso === flags.sso && mine.password === flags.password && mine.pin === flags.pin && mine.link === flags.link && mine.header === flags.header && mine.restricted === flags.restricted;
      if (sameFlags && mine.mode === mode) {
        add({ key, kind: 'service', state: 'match', thing: s.domain, sub: '', says, design: 'The same', writes: false, ticked: false, needs: [] });
      } else {
        const dmine = [mine.sso && 'SSO', mine.password && 'password', mine.pin && 'PIN', mine.link && 'link', mine.header && 'header', mine.restricted && 'restricted'].filter((x): x is string => typeof x === 'string');
        add({ key, kind: 'service', state: 'differ', thing: s.domain, sub: '', says, design: `${mine.mode} · ${dmine.length > 0 ? dmine.join(', ') : 'no sign-in'}`, writes: true, ticked: true, needs: [] }, (d, o) => {
          const now = readNetBird(d, overlayId).services.find((x) => x.id === mine.id);
          return now ? wire(setService(d, now.id, { mode, ...flags }, o), o, now.id) : d;
        });
      }
    } else {
      add({ key, kind: 'service', state: 'unmatched', thing: s.domain, sub: '', says, design: 'Two services in the design share this domain', writes: false, ticked: false, needs: [] });
    }
  }
  if (!incomplete.includes('services')) {
    const readDomains = new Set(rd.services.map((s) => s.domain.trim().toLowerCase()));
    for (const s of view.services) {
      if (!readDomains.has(s.domain)) {
        add({ key: `gone:service:${s.id}`, kind: 'service', state: 'gone', thing: s.domain, sub: '', says: 'Not listed by NetBird any more', design: s.name, writes: true, ticked: false, needs: [] }, (d, o) => removeNetBirdItem(d, s.id, o));
      }
    }
  }
  return { rows, apply };
}

/** The rows a person reviews. */
export function reviewNetBird(doc: Document, overlayId: string, reading: NetBirdReading, incomplete: readonly string[] = []): ReviewRow[] {
  return plan(doc, overlayId, reading, incomplete).rows;
}

const LABEL = 'read NetBird';

/** Writes the rows `keys` as one undo step. A row whose `needs` are not all in `keys` is left out. */
export function acceptNetBird(doc: Document, overlayId: string, reading: NetBirdReading, keys: readonly string[], incomplete: readonly string[] = [], opts: Opts = {}): Document {
  const { rows, apply } = plan(doc, overlayId, reading, incomplete);
  const chosen = new Set(keys);
  const from = doc.batches.length;
  let next = doc;
  // Peers first, so a group finds its devices; groups, resources, policies and services in the order read; what goes last.
  const order: ReviewRow['kind'][] = ['peer', 'group', 'resource', 'policy', 'service'];
  const todo = rows.filter((r) => r.writes && chosen.has(r.key) && r.needs.every((n) => chosen.has(n)));
  for (const kind of order) {
    for (const r of todo.filter((x) => x.kind === kind && x.state !== 'gone')) next = apply.get(r.key)!(next, opts);
  }
  for (const r of todo.filter((x) => x.state === 'gone')) next = apply.get(r.key)!(next, opts);
  return foldIntoOneBatch(next, from, LABEL);
}
