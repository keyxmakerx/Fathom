// NetBird in the design (schema 0.57, ADR-0113): a NetBird network's groups, access policies,
// resources, routing peers and reverse-proxy services, entered by hand so a path trace can name
// the policy that lets a flow cross. Nothing is read from NetBird. No setup key, token, user,
// sign-in value or header has a field: a service keeps only whether SSO, a password and a PIN are
// on. All pure, one undoable batch each.

import { cascadeRemoval } from './cascade';
import { addEdge, addNode, begin, finish, tombstone, type Build } from './freeform';
import {
  archiveField,
  assertHand,
  asString,
  boolField,
  edgesIn,
  edgesOut,
  fieldValue,
  findEdge,
  findNode,
  ipAddr,
  ipPrefix,
  kebab,
  parseNodeId,
  replaceEdge,
  replaceNode,
  requireFieldName,
  text,
  token,
  uint,
  type Document,
  type FieldEntry,
  type GraphNode,
} from './model';

interface Actor {
  actor?: string;
  now?: number;
}

export class NetBirdRefusal extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'NetBirdRefusal';
  }
}

export const POLICY_PROTOCOLS = ['all', 'tcp', 'udp', 'icmp'] as const;
export type PolicyProtocol = (typeof POLICY_PROTOCOLS)[number];
export const SERVICE_MODES = ['http', 'tcp', 'udp', 'tls'] as const;
export type ServiceMode = (typeof SERVICE_MODES)[number];

export const MAX_NAME = 64;
const live = (n: GraphNode): boolean => n.absentSince === undefined;
const isKind = (id: string, kind: string): boolean => id.startsWith(`${kebab(kind)}:`);

export interface NbGroup {
  id: string;
  name: string;
  /** Devices and resources in it. */
  memberIds: string[];
}
export interface NbPolicy {
  id: string;
  name: string;
  protocol: PolicyProtocol;
  /** One port or range per line; '' is every port. */
  ports: string;
  bidirectional: boolean;
  fromIds: string[];
  toIds: string[];
}
export interface NbPeer {
  edgeId: string;
  deviceId: string;
  hostname: string;
  metric: number | null;
  masquerade: boolean | null;
}
export interface NbResource {
  id: string;
  name: string;
  address: string;
  groupIds: string[];
  peers: NbPeer[];
}
export interface NbTarget {
  edgeId: string;
  targetId: string;
  port: number | null;
}
export interface NbService {
  id: string;
  name: string;
  domain: string;
  mode: ServiceMode;
  sso: boolean;
  password: boolean;
  pin: boolean;
  /** A shared link, a header value, and an access restriction (addresses, countries or NetBird only): schema 0.58. */
  link: boolean;
  header: boolean;
  restricted: boolean;
  targets: NbTarget[];
}
export interface NetBirdView {
  groups: NbGroup[];
  policies: NbPolicy[];
  resources: NbResource[];
  services: NbService[];
}

const byName = <T extends { name: string; id: string }>(a: T, b: T): number => a.name.localeCompare(b.name) || (a.id < b.id ? -1 : 1);

function liveChildren(doc: Document, overlayId: string, edge: 'HasOverlayGroup' | 'HasOverlayPolicy' | 'HasOverlayResource' | 'HasOverlayService'): GraphNode[] {
  return edgesOut(doc, overlayId, edge)
    .map((e) => findNode(doc, e.to))
    .filter((n): n is GraphNode => n !== undefined && live(n));
}

const str = (n: { fields: GraphNode['fields'] }, key: string): string => asString(fieldValue(n.fields, key)) ?? '';
const liveTo = (doc: Document, id: string): boolean => {
  const n = findNode(doc, id);
  return n !== undefined && live(n);
};

export function readNetBird(doc: Document, overlayId: string): NetBirdView {
  const groups: NbGroup[] = liveChildren(doc, overlayId, 'HasOverlayGroup').map((n) => ({
    id: n.id,
    name: str(n, 'OverlayGroup.name'),
    memberIds: edgesOut(doc, n.id, 'InOverlayGroup').map((e) => e.to).filter((id) => liveTo(doc, id)),
  }));
  const policies: NbPolicy[] = liveChildren(doc, overlayId, 'HasOverlayPolicy').map((n) => ({
    id: n.id,
    name: str(n, 'OverlayPolicy.name'),
    protocol: (POLICY_PROTOCOLS as readonly string[]).includes(str(n, 'OverlayPolicy.protocol')) ? (str(n, 'OverlayPolicy.protocol') as PolicyProtocol) : 'all',
    ports: str(n, 'OverlayPolicy.ports'),
    bidirectional: fieldValue(n.fields, 'OverlayPolicy.bidirectional') === true,
    fromIds: edgesOut(doc, n.id, 'PolicyFrom').map((e) => e.to).filter((id) => liveTo(doc, id)),
    toIds: edgesOut(doc, n.id, 'PolicyTo').map((e) => e.to).filter((id) => liveTo(doc, id)),
  }));
  const resources: NbResource[] = liveChildren(doc, overlayId, 'HasOverlayResource').map((n) => ({
    id: n.id,
    name: str(n, 'OverlayResource.name'),
    address: str(n, 'OverlayResource.address'),
    groupIds: edgesIn(doc, n.id, 'InOverlayGroup').map((e) => e.from).filter((id) => liveTo(doc, id)),
    peers: edgesOut(doc, n.id, 'RoutedBy')
      .filter((e) => liveTo(doc, e.to))
      .map((e) => {
        const m = fieldValue(e.fields, 'RoutedBy.metric');
        const q = fieldValue(e.fields, 'RoutedBy.masquerade');
        const d = findNode(doc, e.to);
        return {
          edgeId: e.id,
          deviceId: e.to,
          hostname: d ? str(d, 'Device.hostname') : '',
          metric: typeof m === 'number' ? m : null,
          masquerade: typeof q === 'boolean' ? q : null,
        };
      }),
  }));
  const services: NbService[] = liveChildren(doc, overlayId, 'HasOverlayService').map((n) => ({
    id: n.id,
    name: str(n, 'OverlayService.name'),
    domain: str(n, 'OverlayService.domain'),
    mode: (SERVICE_MODES as readonly string[]).includes(str(n, 'OverlayService.mode')) ? (str(n, 'OverlayService.mode') as ServiceMode) : 'http',
    sso: fieldValue(n.fields, 'OverlayService.sso_on') === true,
    password: fieldValue(n.fields, 'OverlayService.password_on') === true,
    pin: fieldValue(n.fields, 'OverlayService.pin_on') === true,
    link: fieldValue(n.fields, 'OverlayService.link_on') === true,
    header: fieldValue(n.fields, 'OverlayService.header_on') === true,
    restricted: fieldValue(n.fields, 'OverlayService.restricted_on') === true,
    targets: edgesOut(doc, n.id, 'ServiceTarget')
      .filter((e) => liveTo(doc, e.to))
      .map((e) => {
        const p = fieldValue(e.fields, 'ServiceTarget.port');
        return { edgeId: e.id, targetId: e.to, port: typeof p === 'number' ? p : null };
      }),
  }));
  groups.sort(byName);
  policies.sort(byName);
  resources.sort(byName);
  services.sort(byName);
  return { groups, policies, resources, services };
}

/** Whether a network holds anything of the NetBird model yet. */
export function hasNetBird(v: NetBirdView): boolean {
  return v.groups.length + v.policies.length + v.resources.length + v.services.length > 0;
}

// ---------------------------------------------------------------------------
// What a person types

export function cleanName(raw: string, what: string): string {
  const v = raw.trim().replace(/\s+/g, ' ');
  if (v === '') throw new NetBirdRefusal(`Give the ${what} a name.`);
  if (v.length > MAX_NAME) throw new NetBirdRefusal(`A name is at most ${MAX_NAME} characters.`);
  return v;
}

/** Ports as typed: `22`, `8000-8100`, one per line or comma-separated. '' means every port. */
export function cleanPorts(raw: string): string {
  const parts = raw.split(/[\n,]/).map((p) => p.trim()).filter((p) => p !== '');
  if (parts.length > 32) throw new NetBirdRefusal('At most 32 ports or ranges.');
  const out: string[] = [];
  for (const p of parts) {
    const m = /^(\d{1,5})(?:\s*-\s*(\d{1,5}))?$/.exec(p);
    const lo = m ? Number(m[1]) : NaN;
    const hi = m && m[2] !== undefined ? Number(m[2]) : lo;
    if (!m || lo < 1 || hi > 65535 || lo > hi) throw new NetBirdRefusal(`That is not a port. Write a number from 1 to 65535, or a range like 8000-8100.`);
    out.push(hi === lo ? String(lo) : `${lo}-${hi}`);
  }
  return out.join('\n');
}

const DOMAIN = /^(?=.{1,253}$)([a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
export function cleanDomain(raw: string): string {
  const v = raw.trim().toLowerCase();
  if (!DOMAIN.test(v)) throw new NetBirdRefusal(`That is not a domain name. Write it like wiki.example.com.`);
  return v;
}

/** A resource's address: an IPv4 address, a prefix or a domain name. */
export function cleanResourceAddress(raw: string): string {
  const v = raw.trim();
  if (v === '') throw new NetBirdRefusal('Give the resource an address, a range or a domain.');
  if (/^[\d.]+\/\d+$/.test(v)) {
    try {
      return ipPrefix(v) as string;
    } catch {
      throw new NetBirdRefusal(`That is not a range. Write it as an address and a length, like 10.20.0.0/24.`);
    }
  }
  if (/^[\d.]+$/.test(v)) {
    try {
      return ipAddr(v) as string;
    } catch {
      throw new NetBirdRefusal(`That is not an IPv4 address.`);
    }
  }
  return cleanDomain(v);
}

// ---------------------------------------------------------------------------
// Writing

function putField(b: Build, id: string, key: string, value: FieldEntry['value'] | undefined): void {
  requireFieldName(key);
  const node = findNode(b.doc, id);
  const element = node ?? findEdge(b.doc, id);
  if (!element) throw new NetBirdRefusal('That is not in the design any more.');
  const existing = element.fields[key];
  const had = existing !== undefined && existing.presence === 'set' ? existing.value : undefined;
  if (had === value) return;
  const prov = assertHand(b.doc, { assertedAt: b.now, assertedBy: b.actor, supersedes: existing?.prov });
  b.doc = existing !== undefined ? archiveField(prov.doc, id, key, existing) : prov.doc;
  const next: FieldEntry = value === undefined ? { presence: 'absent', prov: prov.id } : { presence: 'set', prov: prov.id, value };
  b.ops.push({ type: 'set_field', element: id, key, presence: next.presence, prov: prov.id });
  b.doc = node
    ? replaceNode(b.doc, id, (n) => ({ ...n, fields: { ...n.fields, [key]: next } }))
    : replaceEdge(b.doc, id, (e) => ({ ...e, fields: { ...e.fields, [key]: next } }));
}

function requireNetwork(doc: Document, id: string): void {
  const n = findNode(doc, id);
  if (!n || !live(n) || !isKind(id, 'OverlayNetwork')) throw new NetBirdRefusal('That VPN is not in the design any more.');
}

function requireLive(doc: Document, id: string, kind: string, what: string): void {
  const n = findNode(doc, id);
  if (!n || !live(n) || !isKind(id, kind)) throw new NetBirdRefusal(`That ${what} is not in the design any more.`);
}

/** Replaces the targets of one edge kind from `from` with exactly `ids`. */
function syncEdges(b: Build, from: string, kind: 'PolicyFrom' | 'PolicyTo', ids: readonly string[]): void {
  const have = edgesOut(b.doc, from, kind);
  const want = new Set(ids);
  const drop = have.filter((e) => !want.has(e.to));
  if (drop.length > 0) tombstone(b, new Set(), new Set(drop.map((e) => e.id)));
  const kept = new Set(have.filter((e) => want.has(e.to)).map((e) => e.to));
  for (const id of want) if (!kept.has(id)) addEdge(b, kind, from, id);
}

export interface PolicyInput {
  name: string;
  protocol: PolicyProtocol;
  ports?: string;
  bidirectional?: boolean;
  fromIds?: readonly string[];
  toIds?: readonly string[];
}

function writePolicy(b: Build, id: string, p: Partial<PolicyInput>): void {
  if (p.name !== undefined) putField(b, id, 'OverlayPolicy.name', text(cleanName(p.name, 'policy')));
  if (p.protocol !== undefined) putField(b, id, 'OverlayPolicy.protocol', token(p.protocol));
  if (p.ports !== undefined) {
    const ports = cleanPorts(p.ports);
    putField(b, id, 'OverlayPolicy.ports', ports === '' ? undefined : text(ports));
  }
  if (p.bidirectional !== undefined) putField(b, id, 'OverlayPolicy.bidirectional', p.bidirectional ? boolField(true) : undefined);
  if (p.fromIds !== undefined) syncEdges(b, id, 'PolicyFrom', p.fromIds);
  if (p.toIds !== undefined) syncEdges(b, id, 'PolicyTo', p.toIds);
}

function requireGroups(doc: Document, ids: readonly string[] | undefined): void {
  for (const g of ids ?? []) requireLive(doc, g, 'OverlayGroup', 'group');
}

export function addGroup(doc: Document, overlayId: string, name: string, opts?: Actor): { doc: Document; id: string } {
  requireNetwork(doc, overlayId);
  const clean = cleanName(name, 'group');
  const b = begin(doc, opts);
  const id = addNode(b, 'OverlayGroup', { 'OverlayGroup.name': text(clean) });
  addEdge(b, 'HasOverlayGroup', overlayId, id);
  return { doc: finish(b, 'add NetBird group'), id };
}

export function renameGroup(doc: Document, groupId: string, name: string, opts?: Actor): Document {
  requireLive(doc, groupId, 'OverlayGroup', 'group');
  const b = begin(doc, opts);
  putField(b, groupId, 'OverlayGroup.name', text(cleanName(name, 'group')));
  return finish(b, 'rename NetBird group');
}

/** Puts a device or a resource in a group, or takes it out. */
export function setGroupMember(doc: Document, groupId: string, memberId: string, inGroup: boolean, opts?: Actor): Document {
  requireLive(doc, groupId, 'OverlayGroup', 'group');
  const kind = parseNodeId(memberId).kind;
  if (kind !== 'Device' && kind !== 'OverlayResource') throw new NetBirdRefusal('Only a device or a resource goes in a group.');
  if (!liveTo(doc, memberId)) throw new NetBirdRefusal('That is not in the design any more.');
  const have = edgesOut(doc, groupId, 'InOverlayGroup').filter((e) => e.to === memberId);
  const b = begin(doc, opts);
  if (inGroup && have.length === 0) addEdge(b, 'InOverlayGroup', groupId, memberId);
  if (!inGroup && have.length > 0) tombstone(b, new Set(), new Set(have.map((e) => e.id)));
  return finish(b, inGroup ? 'add to NetBird group' : 'take out of NetBird group');
}

export function addPolicy(doc: Document, overlayId: string, input: PolicyInput, opts?: Actor): { doc: Document; id: string } {
  requireNetwork(doc, overlayId);
  requireGroups(doc, input.fromIds);
  requireGroups(doc, input.toIds);
  const name = cleanName(input.name, 'policy');
  const b = begin(doc, opts);
  const id = addNode(b, 'OverlayPolicy', { 'OverlayPolicy.name': text(name), 'OverlayPolicy.protocol': token(input.protocol) });
  addEdge(b, 'HasOverlayPolicy', overlayId, id);
  writePolicy(b, id, { ports: input.ports, bidirectional: input.bidirectional, fromIds: input.fromIds, toIds: input.toIds });
  return { doc: finish(b, 'add NetBird policy'), id };
}

export function setPolicy(doc: Document, policyId: string, patch: Partial<PolicyInput>, opts?: Actor): Document {
  requireLive(doc, policyId, 'OverlayPolicy', 'policy');
  requireGroups(doc, patch.fromIds);
  requireGroups(doc, patch.toIds);
  const b = begin(doc, opts);
  writePolicy(b, policyId, patch);
  return finish(b, 'change NetBird policy');
}

export function addResource(doc: Document, overlayId: string, input: { name: string; address: string }, opts?: Actor): { doc: Document; id: string } {
  requireNetwork(doc, overlayId);
  const name = cleanName(input.name, 'resource');
  const address = cleanResourceAddress(input.address);
  const b = begin(doc, opts);
  const id = addNode(b, 'OverlayResource', { 'OverlayResource.name': text(name), 'OverlayResource.address': text(address) });
  addEdge(b, 'HasOverlayResource', overlayId, id);
  return { doc: finish(b, 'add NetBird resource'), id };
}

export function setResource(doc: Document, resourceId: string, patch: { name?: string; address?: string }, opts?: Actor): Document {
  requireLive(doc, resourceId, 'OverlayResource', 'resource');
  const b = begin(doc, opts);
  if (patch.name !== undefined) putField(b, resourceId, 'OverlayResource.name', text(cleanName(patch.name, 'resource')));
  if (patch.address !== undefined) putField(b, resourceId, 'OverlayResource.address', text(cleanResourceAddress(patch.address)));
  return finish(b, 'change NetBird resource');
}

/** Makes a device a routing peer of a resource, or changes its metric and masquerade. `null` clears one. */
export function setRoutingPeer(doc: Document, resourceId: string, deviceId: string, patch: { metric?: number | null; masquerade?: boolean | null }, opts?: Actor): Document {
  requireLive(doc, resourceId, 'OverlayResource', 'resource');
  if (parseNodeId(deviceId).kind !== 'Device' || !liveTo(doc, deviceId)) throw new NetBirdRefusal('That device is not in the design any more.');
  const b = begin(doc, opts);
  const edgeId = edgesOut(b.doc, resourceId, 'RoutedBy').find((e) => e.to === deviceId)?.id ?? addEdge(b, 'RoutedBy', resourceId, deviceId);
  if (patch.metric !== undefined) putField(b, edgeId, 'RoutedBy.metric', patch.metric === null ? undefined : uint(patch.metric, 16));
  if (patch.masquerade !== undefined) putField(b, edgeId, 'RoutedBy.masquerade', patch.masquerade === null ? undefined : boolField(patch.masquerade));
  return finish(b, 'change NetBird routing peer');
}

export function removeRoutingPeer(doc: Document, resourceId: string, deviceId: string, opts?: Actor): Document {
  const edges = edgesOut(doc, resourceId, 'RoutedBy').filter((e) => e.to === deviceId);
  if (edges.length === 0) return doc;
  const b = begin(doc, opts);
  tombstone(b, new Set(), new Set(edges.map((e) => e.id)));
  return finish(b, 'remove NetBird routing peer');
}

export interface ServiceInput {
  name: string;
  domain: string;
  mode: ServiceMode;
  sso?: boolean;
  password?: boolean;
  pin?: boolean;
  link?: boolean;
  header?: boolean;
  restricted?: boolean;
}

function writeService(b: Build, id: string, p: Partial<ServiceInput>): void {
  if (p.name !== undefined) putField(b, id, 'OverlayService.name', text(cleanName(p.name, 'service')));
  if (p.domain !== undefined) putField(b, id, 'OverlayService.domain', text(cleanDomain(p.domain)));
  if (p.mode !== undefined) putField(b, id, 'OverlayService.mode', token(p.mode));
  if (p.sso !== undefined) putField(b, id, 'OverlayService.sso_on', p.sso ? boolField(true) : undefined);
  if (p.password !== undefined) putField(b, id, 'OverlayService.password_on', p.password ? boolField(true) : undefined);
  if (p.pin !== undefined) putField(b, id, 'OverlayService.pin_on', p.pin ? boolField(true) : undefined);
  if (p.link !== undefined) putField(b, id, 'OverlayService.link_on', p.link ? boolField(true) : undefined);
  if (p.header !== undefined) putField(b, id, 'OverlayService.header_on', p.header ? boolField(true) : undefined);
  if (p.restricted !== undefined) putField(b, id, 'OverlayService.restricted_on', p.restricted ? boolField(true) : undefined);
}

export function addService(doc: Document, overlayId: string, input: ServiceInput, opts?: Actor): { doc: Document; id: string } {
  requireNetwork(doc, overlayId);
  const name = cleanName(input.name, 'service');
  const domain = cleanDomain(input.domain);
  const b = begin(doc, opts);
  const id = addNode(b, 'OverlayService', { 'OverlayService.name': text(name), 'OverlayService.domain': text(domain), 'OverlayService.mode': token(input.mode) });
  addEdge(b, 'HasOverlayService', overlayId, id);
  writeService(b, id, { sso: input.sso, password: input.password, pin: input.pin, link: input.link, header: input.header, restricted: input.restricted });
  return { doc: finish(b, 'add NetBird service'), id };
}

export function setService(doc: Document, serviceId: string, patch: Partial<ServiceInput>, opts?: Actor): Document {
  requireLive(doc, serviceId, 'OverlayService', 'service');
  const b = begin(doc, opts);
  writeService(b, serviceId, patch);
  return finish(b, 'change NetBird service');
}

/** Points a service at a device or a resource, or changes the port. */
export function setServiceTarget(doc: Document, serviceId: string, targetId: string, port: number | null, opts?: Actor): Document {
  requireLive(doc, serviceId, 'OverlayService', 'service');
  const kind = parseNodeId(targetId).kind;
  if ((kind !== 'Device' && kind !== 'OverlayResource') || !liveTo(doc, targetId)) throw new NetBirdRefusal('A service points at a device or a resource in the design.');
  const b = begin(doc, opts);
  const edgeId = edgesOut(b.doc, serviceId, 'ServiceTarget').find((e) => e.to === targetId)?.id ?? addEdge(b, 'ServiceTarget', serviceId, targetId);
  putField(b, edgeId, 'ServiceTarget.port', port === null ? undefined : uint(port, 16));
  return finish(b, 'change NetBird service target');
}

export function removeServiceTarget(doc: Document, serviceId: string, targetId: string, opts?: Actor): Document {
  const edges = edgesOut(doc, serviceId, 'ServiceTarget').filter((e) => e.to === targetId);
  if (edges.length === 0) return doc;
  const b = begin(doc, opts);
  tombstone(b, new Set(), new Set(edges.map((e) => e.id)));
  return finish(b, 'remove NetBird service target');
}

/** Removes a group, policy, resource or service, and every edge that touches it. */
export function removeNetBirdItem(doc: Document, id: string, opts?: Actor): Document {
  const kind = parseNodeId(id).kind;
  if (!['OverlayGroup', 'OverlayPolicy', 'OverlayResource', 'OverlayService'].includes(kind) || !liveTo(doc, id)) return doc;
  const cascade = cascadeRemoval(doc, id);
  const edgeIds = new Set(cascade.edgeIds);
  for (const e of doc.edges) if (e.absentSince === undefined && (cascade.nodeIds.has(e.from) || cascade.nodeIds.has(e.to))) edgeIds.add(e.id);
  const b = begin(doc, opts);
  tombstone(b, cascade.nodeIds, edgeIds);
  return finish(b, `remove NetBird ${kind.replace('Overlay', '').toLowerCase()}`);
}

/** The ids a VPN's removal takes with it: its NetBird records and every edge touching them. */
export function netBirdRemoval(doc: Document, overlayId: string): { nodeIds: Set<string>; edgeIds: Set<string> } {
  const cascade = cascadeRemoval(doc, overlayId);
  const edgeIds = new Set(cascade.edgeIds);
  for (const e of doc.edges) if (e.absentSince === undefined && (cascade.nodeIds.has(e.from) || cascade.nodeIds.has(e.to))) edgeIds.add(e.id);
  return { nodeIds: cascade.nodeIds, edgeIds };
}
