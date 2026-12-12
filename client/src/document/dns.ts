// MOD-12 — DNS: a DnsServer a Device or a Container runs (HasDnsServer), the DnsZones a Site holds (HasDnsZone) that it
// answers for (Serves, server to zone), and where it sends the rest (Forwards, server to server, with an optional
// `domain`; `forwarders` on the server are the addresses outside the design). "Unbound forwards to Ruby" is one edge,
// not a note. One batch per call, so one undo step (ADR-0053); nothing is written on a refusal. This records what a
// config SAYS: nothing here queries a server or resolves a name (invariant 2).
//
// The rules that refuse a write are Rust (`fathom-workspace`'s guards and the `Fqdn` and `IpAddr` scalars), reached
// through `checkedDnsChange`; none is written again here: a second server of the same software on one box, a server
// that forwards to itself, the same forward or the same zone served twice, a zone named twice on a Site, a zone name,
// a domain or a forwarder that is not one. All this file does to a name is write it the way the scalar stores it
// (ASCII capitals folded down, spaces around it dropped), and to a list of addresses is trim it. What it refuses on its
// own is only what is about the call and not the design: a thing that is not in the design, the wrong kind of thing, a
// word that is not one of the choices, and a change that changes nothing.

import { setFieldEntry } from './edit';
import { checkedDocument, type GuardChecker } from './guards';
import {
  asString,
  assertHand,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  formatEdgeId,
  formatNodeId,
  isWellFormedUnicode,
  text,
  token,
  withBatch,
  withEdge,
  withNode,
  type Document,
  type FieldEntry,
  type GraphEdge,
  type GraphNode,
  type Op,
} from './model';
import { resolve, type Actor } from './networks';
import { deviceLabel, hostDeviceOf, isLive, nodeKind, siteOrNew, tombstones } from './siteOwned';
import { truncateUtf8 } from './undo';
import { newUlid } from './ulid';
import type { CanonValue } from './canon';

export const DNS_SOFTWARE = ['unbound', 'dnsmasq', 'bind', 'pihole', 'adguard_home', 'coredns', 'powerdns', 'technitium', 'windows', 'other'] as const;
export type DnsSoftware = (typeof DNS_SOFTWARE)[number];

export const DNS_ROLES = ['resolver', 'authoritative', 'both'] as const;
export type DnsRole = (typeof DNS_ROLES)[number];

/** What a person reads for each software, and for a token this build does not know. */
export const DNS_SOFTWARE_WORDS: Readonly<Record<DnsSoftware, string>> = {
  unbound: 'Unbound',
  dnsmasq: 'dnsmasq',
  bind: 'BIND',
  pihole: 'Pi-hole',
  adguard_home: 'AdGuard Home',
  coredns: 'CoreDNS',
  powerdns: 'PowerDNS',
  technitium: 'Technitium',
  windows: 'Windows DNS',
  other: 'Another DNS server',
};

export const DNS_ROLE_WORDS: Readonly<Record<DnsRole, string>> = { resolver: 'resolver', authoritative: 'authoritative', both: 'resolver and authoritative' };

export const softwareWords = (software: string): string => (DNS_SOFTWARE_WORDS as Readonly<Record<string, string>>)[software] ?? 'A DNS server';

export const roleWords = (role: string): string => (DNS_ROLE_WORDS as Readonly<Record<string, string>>)[role] ?? '';

/** The one line the section carries under its lists. */
export const DNS_FOOTNOTE = 'Fathom records what the config says. It never asks a DNS server anything.';

export type DnsRefusalCode = 'unknown-reference' | 'wrong-kind' | 'bad-text' | 'bad-software' | 'bad-role' | 'nothing-to-change';

export class DnsRefusalError extends Error {
  readonly code: DnsRefusalCode;
  constructor(code: DnsRefusalCode, message: string) {
    super(message);
    this.name = 'DnsRefusalError';
    this.code = code;
  }
}

function refuse(code: DnsRefusalCode, message: string): never {
  throw new DnsRefusalError(code, message);
}

// ---------------------------------------------------------------------------
// Reading

/** A server as another server's line names it: whose it is, and what it runs. */
export interface DnsServerRef {
  id: string;
  ownerId: string;
  /** "ruby", the device's hostname or the container's name. */
  ownerName: string;
  /** The device a container's server is on, for the words ("pihole on dockerhost"); null for a device's own. */
  onHost: string | null;
  software: string;
  softwareWords: string;
  /** "ruby (Pi-hole)", "pihole on dockerhost (Pi-hole)": what a picker shows. */
  label: string;
}

export interface ForwardView {
  edgeId: string;
  to: DnsServerRef;
  /** The domain forwarded; null means every name. */
  domain: string | null;
}

/** A forward that arrives at a server: the target's quiet line, "Ruby answers forwards from Painite". */
export interface AnsweredForwardView {
  edgeId: string;
  from: DnsServerRef;
  domain: string | null;
}

export interface DnsZoneView {
  id: string;
  name: string;
  note: string;
}

export interface ServedZoneView {
  edgeId: string;
  zone: DnsZoneView;
}

export interface DnsServerView extends DnsServerRef {
  role: string;
  /** Addresses outside the design, for every name. */
  forwarders: string[];
  note: string;
  forwards: ForwardView[];
  answers: AnsweredForwardView[];
  zones: ServedZoneView[];
}

/** A container's part of the Containers section. */
export interface ContainerDns {
  id: string;
  name: string;
  servers: DnsServerView[];
}

/** What a device's panel reads. */
export interface DeviceDns {
  deviceId: string;
  deviceName: string;
  /** The servers the device itself runs. */
  own: DnsServerView[];
  containers: ContainerDns[];
}

const liveEdge = (doc: Document, e: GraphEdge | undefined, end: 'from' | 'to'): e is GraphEdge => e !== undefined && isLive(e) && isLive(findNode(doc, e[end]));

/** The device or container that runs the server, when it is still there. */
function ownerOf(doc: Document, serverId: string): string | undefined {
  return edgesIn(doc, serverId, 'HasDnsServer').find((e) => liveEdge(doc, e, 'from'))?.from;
}

function ownerName(doc: Document, ownerId: string): { name: string; onHost: string | null } {
  if (nodeKind(ownerId) === 'Container') {
    const host = hostDeviceOf(doc, ownerId);
    return { name: asString(fieldValue(findNode(doc, ownerId)?.fields ?? {}, 'Container.name')) ?? 'a container', onHost: host === undefined ? null : deviceLabel(doc, host) };
  }
  return { name: deviceLabel(doc, ownerId), onHost: null };
}

/** The server as a line names it, or null when it, or what runs it, is gone. */
function refOf(doc: Document, id: string): DnsServerRef | null {
  const n = findNode(doc, id);
  if (n === undefined || !isLive(n) || nodeKind(id) !== 'DnsServer') return null;
  const ownerId = ownerOf(doc, id);
  if (ownerId === undefined) return null;
  const software = asString(fieldValue(n.fields, 'DnsServer.software')) ?? 'other';
  const words = softwareWords(software);
  const { name, onHost } = ownerName(doc, ownerId);
  return { id, ownerId, ownerName: name, onHost, software, softwareWords: words, label: `${name}${onHost === null ? '' : ` on ${onHost}`} (${words})` };
}

function zoneOf(n: GraphNode): DnsZoneView {
  return { id: n.id, name: asString(fieldValue(n.fields, 'DnsZone.name')) ?? '', note: asString(fieldValue(n.fields, 'DnsZone.note')) ?? '' };
}

const domainOf = (e: GraphEdge): string | null => {
  const d = asString(fieldValue(e.fields, 'Forwards.domain')) ?? '';
  return d === '' ? null : d;
};

/** Forwards with no domain first, then by domain, then by where they go: the order a person reads them in. */
const forwardOrder = (a: { domain: string | null }, b: { domain: string | null }): number => (a.domain ?? '').localeCompare(b.domain ?? '');

function viewOf(doc: Document, ref: DnsServerRef): DnsServerView {
  const n = findNode(doc, ref.id)!;
  const forwarders = fieldValue(n.fields, 'DnsServer.forwarders');
  const forwards: ForwardView[] = [];
  for (const e of edgesOut(doc, ref.id, 'Forwards')) {
    if (!isLive(e)) continue;
    const to = refOf(doc, e.to);
    if (to !== null) forwards.push({ edgeId: e.id, to, domain: domainOf(e) });
  }
  const answers: AnsweredForwardView[] = [];
  for (const e of edgesIn(doc, ref.id, 'Forwards')) {
    if (!isLive(e)) continue;
    const from = refOf(doc, e.from);
    if (from !== null) answers.push({ edgeId: e.id, from, domain: domainOf(e) });
  }
  const zones: ServedZoneView[] = [];
  for (const e of edgesOut(doc, ref.id, 'Serves')) {
    const z = findNode(doc, e.to);
    if (isLive(e) && z !== undefined && isLive(z)) zones.push({ edgeId: e.id, zone: zoneOf(z) });
  }
  return {
    ...ref,
    role: asString(fieldValue(n.fields, 'DnsServer.role')) ?? 'resolver',
    forwarders: Array.isArray(forwarders) ? forwarders.filter((f): f is string => typeof f === 'string') : [],
    note: asString(fieldValue(n.fields, 'DnsServer.note')) ?? '',
    forwards: forwards.sort(forwardOrder),
    answers: answers.sort((a, b) => a.from.label.localeCompare(b.from.label) || forwardOrder(a, b)),
    zones: zones.sort((a, b) => a.zone.name.localeCompare(b.zone.name)),
  };
}

const byWords = (a: DnsServerRef, b: DnsServerRef): number => a.softwareWords.localeCompare(b.softwareWords) || a.id.localeCompare(b.id);

/** One server, read as the panel reads it; null when it or its owner is gone. */
export function dnsServer(doc: Document, id: string): DnsServerView | null {
  const ref = refOf(doc, id);
  return ref === null ? null : viewOf(doc, ref);
}

/** The live servers a device or container runs. */
export function dnsServersOf(doc: Document, ownerId: string): DnsServerView[] {
  const refs: DnsServerRef[] = [];
  for (const e of edgesOut(doc, ownerId, 'HasDnsServer')) {
    if (!isLive(e)) continue;
    const ref = refOf(doc, e.to);
    if (ref !== null) refs.push(ref);
  }
  return refs.sort(byWords).map((r) => viewOf(doc, r));
}

/** A device's panel (by the device, or by its chassis): its own servers and each container's. */
export function dnsOfDevice(doc: Document, id: string): DeviceDns | null {
  const deviceId = id.startsWith('chassis:') ? edgesIn(doc, id, 'HasChassis').find((e) => isLive(findNode(doc, e.from)))?.from : id;
  if (deviceId === undefined || !isLive(findNode(doc, deviceId)) || nodeKind(deviceId) !== 'Device') return null;
  const containers: ContainerDns[] = [];
  for (const hc of edgesOut(doc, deviceId, 'HasContainer')) {
    const c = findNode(doc, hc.to);
    if (!isLive(hc) || c === undefined || !isLive(c)) continue;
    containers.push({ id: c.id, name: asString(fieldValue(c.fields, 'Container.name')) ?? 'a container', servers: dnsServersOf(doc, c.id) });
  }
  return { deviceId, deviceName: deviceLabel(doc, deviceId), own: dnsServersOf(doc, deviceId), containers: containers.sort((a, b) => a.name.localeCompare(b.name)) };
}

/** What a forward can point at: every server in the design, the one asking too (the guards say what it may not do). */
export function dnsServerChoices(doc: Document): DnsServerRef[] {
  const out: DnsServerRef[] = [];
  for (const n of doc.nodes) {
    if (!isLive(n) || !n.id.startsWith('dns-server:')) continue;
    const ref = refOf(doc, n.id);
    if (ref !== null) out.push(ref);
  }
  return out.sort((a, b) => a.label.localeCompare(b.label) || a.id.localeCompare(b.id));
}

/** Every zone in the design that a Site still holds, by name. */
export function dnsZoneChoices(doc: Document): DnsZoneView[] {
  const out: DnsZoneView[] = [];
  for (const n of doc.nodes) {
    if (!isLive(n) || !n.id.startsWith('dns-zone:')) continue;
    if (!edgesIn(doc, n.id, 'HasDnsZone').some((e) => liveEdge(doc, e, 'from'))) continue;
    out.push(zoneOf(n));
  }
  return out.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
}

// ---------------------------------------------------------------------------
// Writing

/** The name as the scalar stores it: spaces around it dropped and ASCII capitals folded down. Non-ASCII letters are
 * left as they are, for the Rust guard to refuse. */
export const storedName = (name: string): string => name.trim().replace(/[A-Z]/g, (c) => c.toLowerCase());

/** The addresses in a box a person typed ("1.1.1.1, 9.9.9.9"): split at commas, semicolons and spaces, nothing else
 * done to them, so that what the Rust scalar refuses is refused in its words. */
export const splitAddresses = (input: string): string[] => input.split(/[\s,;]+/).filter((a) => a !== '');

/** Addresses as stored: each trimmed, an empty one and a repeat of an earlier one dropped. */
function addressList(list: readonly string[]): string[] {
  const out: string[] = [];
  for (const raw of list) {
    if (!isWellFormedUnicode(raw)) refuse('bad-text', 'That address has a character that cannot be stored.');
    const a = raw.trim();
    if (a !== '' && !out.includes(a)) out.push(a);
  }
  return out;
}

function checkSoftware(software: string): asserts software is DnsSoftware {
  if (!(DNS_SOFTWARE as readonly string[]).includes(software)) refuse('bad-software', `"${truncateUtf8(software, 30)}" is not one of the DNS servers Fathom lists. Pick "Another DNS server" and say which in the note.`);
}

function checkRole(role: string): asserts role is DnsRole {
  if (!(DNS_ROLES as readonly string[]).includes(role)) refuse('bad-role', 'A DNS server is a resolver, authoritative, or both.');
}

function checkNote(note: string | null | undefined): void {
  if (note != null && !isWellFormedUnicode(note)) refuse('bad-text', 'That note has a character that cannot be stored.');
}

function requireLive(doc: Document, id: string, kinds: readonly string[], what: string): void {
  const kind = nodeKind(id);
  if (!isLive(findNode(doc, id)) || kind === null) refuse('unknown-reference', `"${id}" is not in this document`);
  if (!kinds.includes(kind)) refuse('wrong-kind', `A ${kind} is not ${what}.`);
}

function requireServer(doc: Document, id: string): DnsServerRef {
  const ref = nodeKind(id) === 'DnsServer' ? refOf(doc, id) : null;
  if (ref === null) refuse('unknown-reference', `"${id}" is not a live DNS server in this document`);
  return ref;
}

/** What a server's batch label calls it: "Unbound on ruby". User text, so every label is cut to the engine's limit. */
const serverWords = (ref: DnsServerRef): string => `${ref.softwareWords} on ${ref.ownerName}`;

/** A node added to `working` and `ops`, with the fields given (an undefined one is left out). */
function newNode(working: Document, now: number, actor: string, ops: Op[], kind: 'DnsServer' | 'DnsZone', fields: readonly (readonly [string, CanonValue | undefined])[]): { doc: Document; id: string } {
  const existence = assertHand(working, { assertedAt: now, assertedBy: actor });
  let next = existence.doc;
  const id = formatNodeId(kind, newUlid(now));
  const entries: Record<string, FieldEntry> = {};
  const fieldOps: Op[] = [];
  for (const [key, value] of fields) {
    if (value === undefined) continue;
    const built = setFieldEntry(next, now, actor, id, undefined, key, value);
    next = built.doc;
    entries[key] = built.entry;
    fieldOps.push(built.op);
  }
  ops.push({ type: 'add_node', node: id, prov: existence.id }, ...fieldOps);
  return { doc: withNode(next, { id, existence: existence.id, fields: entries }), id };
}

/** An edge added to `working` and `ops`; `domain` goes on a Forwards edge as a field of the edge. */
function newEdge(working: Document, now: number, actor: string, ops: Op[], kind: 'HasDnsServer' | 'HasDnsZone' | 'Serves' | 'Forwards', from: string, to: string, domain?: string): Document {
  const prov = assertHand(working, { assertedAt: now, assertedBy: actor });
  let next = prov.doc;
  const id = formatEdgeId(kind, newUlid(now));
  const fields: Record<string, FieldEntry> = {};
  const fieldOps: Op[] = [];
  if (domain !== undefined) {
    const built = setFieldEntry(next, now, actor, id, undefined, 'Forwards.domain', text(domain));
    next = built.doc;
    fields['Forwards.domain'] = built.entry;
    fieldOps.push(built.op);
  }
  ops.push({ type: 'add_edge', edge: id, from, to, prov: prov.id }, ...fieldOps);
  return withEdge(next, { id, from, to, prov: prov.id, fields });
}

export interface AddDnsServerOptions {
  /** The Device or Container that runs it. */
  ownerId: string;
  software: string;
  role: string;
  /** Outside forwarders, as typed: the scalar says whether each is an address. */
  forwarders?: readonly string[];
  note?: string;
}

/** Adds a DNS server to a device or container. The guards refuse a second of the same software there. */
export function addDnsServer(doc: Document, opts: AddDnsServerOptions, actorOpts?: Actor): Document {
  requireLive(doc, opts.ownerId, ['Device', 'Container'], 'something that runs a DNS server');
  checkSoftware(opts.software);
  checkRole(opts.role);
  checkNote(opts.note);
  const forwarders = addressList(opts.forwarders ?? []);
  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  const node = newNode(doc, now, actor, ops, 'DnsServer', [
    ['DnsServer.software', token(opts.software)],
    ['DnsServer.role', token(opts.role)],
    ['DnsServer.forwarders', forwarders.length === 0 ? undefined : forwarders],
    ['DnsServer.note', opts.note == null || opts.note.trim() === '' ? undefined : text(opts.note)],
  ]);
  const working = newEdge(node.doc, now, actor, ops, 'HasDnsServer', opts.ownerId, node.id);
  const owner = ownerName(doc, opts.ownerId).name;
  return withBatch(working, { id: newUlid(now), label: truncateUtf8(`add DNS server ${softwareWords(opts.software)} on ${owner}`), ops });
}

/** The fields of a server a person may change. A key left out is not touched; `null` clears `forwarders` and `note`. */
export interface DnsServerPatch {
  software?: string;
  role?: string;
  forwarders?: readonly string[] | null;
  note?: string | null;
}

const sameList = (a: CanonValue | undefined, b: readonly string[]): boolean => Array.isArray(a) ? a.length === b.length && a.every((x, i) => x === b[i]) : b.length === 0;

/** Changes what `patch` names, and only what differs from what the server holds, as one change. */
export function updateDnsServer(doc: Document, id: string, patch: DnsServerPatch, actorOpts?: Actor): Document {
  const ref = requireServer(doc, id);
  const held = findNode(doc, id)!.fields;
  const changes: [string, CanonValue | undefined][] = [];
  if (patch.software !== undefined) {
    checkSoftware(patch.software);
    if (patch.software !== ref.software) changes.push(['DnsServer.software', token(patch.software)]);
  }
  if (patch.role !== undefined) {
    checkRole(patch.role);
    if (patch.role !== (asString(fieldValue(held, 'DnsServer.role')) ?? '')) changes.push(['DnsServer.role', token(patch.role)]);
  }
  if (patch.forwarders !== undefined) {
    const list = addressList(patch.forwarders ?? []);
    if (!sameList(fieldValue(held, 'DnsServer.forwarders'), list)) changes.push(['DnsServer.forwarders', list.length === 0 ? undefined : list]);
  }
  if (patch.note !== undefined) {
    checkNote(patch.note);
    const note = patch.note === null || patch.note.trim() === '' ? '' : patch.note;
    if (note !== (asString(fieldValue(held, 'DnsServer.note')) ?? '')) changes.push(['DnsServer.note', note === '' ? undefined : text(note)]);
  }
  if (changes.length === 0) refuse('nothing-to-change', 'Nothing was changed.');

  const { actor, now } = resolve(actorOpts);
  let working = doc;
  const ops: Op[] = [];
  const entries: Record<string, FieldEntry> = { ...held };
  for (const [key, value] of changes) {
    const built = setFieldEntry(working, now, actor, id, entries[key], key, value);
    working = built.doc;
    entries[key] = built.entry;
    ops.push(built.op);
  }
  working = { ...working, nodes: working.nodes.map((n) => (n.id === id ? { ...n, fields: entries } : n)) };
  const label = patch.software !== undefined ? softwareWords(patch.software) : ref.softwareWords;
  return withBatch(working, { id: newUlid(now), label: truncateUtf8(`set DNS server ${label} on ${ref.ownerName}`), ops });
}

/** Sets the forwarders outside the design for every name (an empty list clears them). */
export const setForwarders = (doc: Document, id: string, forwarders: readonly string[], actorOpts?: Actor): Document => updateDnsServer(doc, id, { forwarders }, actorOpts);

/** The nodes and edges that go when the servers `ids` go: each server, its owner's containment edge, every forward in or
 * out of it, and every zone it serves (the zone stays). Shared with removing a container, whose servers go with it. */
export function dnsServerDrops(doc: Document, ids: Iterable<string>): { nodes: Set<string>; edges: Set<string> } {
  const nodes = new Set<string>();
  const edges = new Set<string>();
  for (const id of ids) {
    if (!isLive(findNode(doc, id))) continue;
    nodes.add(id);
    for (const e of [...edgesIn(doc, id, 'HasDnsServer'), ...edgesIn(doc, id, 'Forwards'), ...edgesOut(doc, id, 'Forwards'), ...edgesOut(doc, id, 'Serves')]) {
      if (isLive(e)) edges.add(e.id);
    }
  }
  return { nodes, edges };
}

/** Removes the server from the design with its forwards and the zones it served. The box that ran it, the servers that
 * were forwarded to, and the zones stay. */
export function removeDnsServer(doc: Document, id: string, actorOpts?: Actor): Document {
  const ref = requireServer(doc, id);
  const { actor, now } = resolve(actorOpts);
  const drops = dnsServerDrops(doc, [id]);
  const dropped = tombstones(doc, now, actor, drops.nodes, drops.edges);
  return withBatch(dropped.doc, { id: newUlid(now), label: truncateUtf8(`remove DNS server ${serverWords(ref)}`), ops: dropped.ops });
}

export interface AddForwardOptions {
  serverId: string;
  /** Another server in the design (the guards refuse the same one). */
  targetId: string;
  /** The domain forwarded; absent or blank means every name. */
  domain?: string | null;
}

/** Makes `serverId` forward to `targetId`, for every name or for one domain. The guards refuse a forward to itself, the
 * same forward twice, and a domain that is not a name. */
export function addForward(doc: Document, opts: AddForwardOptions, actorOpts?: Actor): Document {
  const from = requireServer(doc, opts.serverId);
  const to = requireServer(doc, opts.targetId);
  if (opts.domain != null && !isWellFormedUnicode(opts.domain)) refuse('bad-text', 'That domain has a character that cannot be stored.');
  const domain = opts.domain == null || opts.domain.trim() === '' ? undefined : storedName(opts.domain);
  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  const working = newEdge(doc, now, actor, ops, 'Forwards', opts.serverId, opts.targetId, domain);
  const what = domain === undefined ? '' : ` ${domain}`;
  return withBatch(working, { id: newUlid(now), label: truncateUtf8(`forward${what} from ${serverWords(from)} to ${serverWords(to)}`), ops });
}

/** Removes one forward; both servers stay. */
export function removeForward(doc: Document, edgeId: string, actorOpts?: Actor): Document {
  const edge = doc.edges.find((e) => e.id === edgeId);
  if (edge === undefined || !isLive(edge) || !edgeId.startsWith('forwards:')) refuse('unknown-reference', `"${edgeId}" is not a live forward in this document`);
  const { actor, now } = resolve(actorOpts);
  const dropped = tombstones(doc, now, actor, new Set(), new Set([edgeId]));
  const from = refOf(doc, edge.from);
  return withBatch(dropped.doc, { id: newUlid(now), label: truncateUtf8(`remove forward${from === null ? '' : ` from ${serverWords(from)}`}`), ops: dropped.ops });
}

/** A zone to serve: one the design has, or a new one named here, made on the Site of the box that runs the server. */
export type ZoneChoice = { zoneId: string } | { name: string; note?: string };

/** Makes `serverId` serve a zone. A new zone goes on the Site of the server's device (a design with no Site gets one in
 * the same batch). The guards refuse a zone name the Site already holds, the same zone twice, and a name that is not one. */
export function serveZone(doc: Document, opts: { serverId: string; zone: ZoneChoice }, actorOpts?: Actor): Document {
  const ref = requireServer(doc, opts.serverId);
  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  let working = doc;
  let zoneId: string;
  let zoneName: string;
  if ('zoneId' in opts.zone) {
    requireLive(doc, opts.zone.zoneId, ['DnsZone'], 'a zone');
    zoneId = opts.zone.zoneId;
    zoneName = asString(fieldValue(findNode(doc, zoneId)?.fields ?? {}, 'DnsZone.name')) ?? '';
  } else {
    if (!isWellFormedUnicode(opts.zone.name)) refuse('bad-text', 'That zone name has a character that cannot be stored.');
    checkNote(opts.zone.note);
    zoneName = storedName(opts.zone.name);
    const site = siteOrNew(doc, now, actor, ops, hostDeviceOf(doc, ref.ownerId));
    const node = newNode(site.doc, now, actor, ops, 'DnsZone', [
      ['DnsZone.name', text(zoneName)],
      ['DnsZone.note', opts.zone.note == null || opts.zone.note.trim() === '' ? undefined : text(opts.zone.note)],
    ]);
    zoneId = node.id;
    working = newEdge(node.doc, now, actor, ops, 'HasDnsZone', site.siteId, zoneId);
  }
  working = newEdge(working, now, actor, ops, 'Serves', opts.serverId, zoneId);
  return withBatch(working, { id: newUlid(now), label: truncateUtf8(`serve zone ${zoneName} on ${serverWords(ref)}`.trim()), ops });
}

/** Stops a server serving a zone: the edge goes, the zone stays for another server to pick. */
export function stopServing(doc: Document, edgeId: string, actorOpts?: Actor): Document {
  const edge = doc.edges.find((e) => e.id === edgeId);
  if (edge === undefined || !isLive(edge) || !edgeId.startsWith('serves:')) refuse('unknown-reference', `"${edgeId}" is not a live zone served in this document`);
  const { actor, now } = resolve(actorOpts);
  const dropped = tombstones(doc, now, actor, new Set(), new Set([edgeId]));
  const zone = asString(fieldValue(findNode(doc, edge.to)?.fields ?? {}, 'DnsZone.name')) ?? '';
  return withBatch(dropped.doc, { id: newUlid(now), label: truncateUtf8(`stop serving zone ${zone}`.trim()), ops: dropped.ops });
}

// ---------------------------------------------------------------------------
// The editor's one entry: a change, checked by the Rust guards before it is applied

export type DnsChange =
  | { kind: 'add-server'; fields: AddDnsServerOptions }
  | { kind: 'edit-server'; id: string; patch: DnsServerPatch }
  | { kind: 'remove-server'; id: string }
  | { kind: 'add-forward'; fields: AddForwardOptions }
  | { kind: 'remove-forward'; edgeId: string }
  | { kind: 'serve-zone'; serverId: string; zone: ZoneChoice }
  | { kind: 'stop-serving'; edgeId: string };

function applyDnsChange(doc: Document, change: DnsChange, actorOpts?: Actor): Document {
  switch (change.kind) {
    case 'add-server':
      return addDnsServer(doc, change.fields, actorOpts);
    case 'edit-server':
      return updateDnsServer(doc, change.id, change.patch, actorOpts);
    case 'remove-server':
      return removeDnsServer(doc, change.id, actorOpts);
    case 'add-forward':
      return addForward(doc, change.fields, actorOpts);
    case 'remove-forward':
      return removeForward(doc, change.edgeId, actorOpts);
    case 'serve-zone':
      return serveZone(doc, { serverId: change.serverId, zone: change.zone }, actorOpts);
    case 'stop-serving':
      return stopServing(doc, change.edgeId, actorOpts);
  }
}

/** The document with `change` made, or the words that refused it: this module's own, then every Rust guard's. The
 * engine must hold `doc` (the guards read the design the change is made to). */
export function checkedDnsChange(engine: GuardChecker, doc: Document, change: DnsChange, actorOpts?: Actor): { doc: Document } | { refused: string } {
  let next: Document;
  try {
    next = applyDnsChange(doc, change, actorOpts);
  } catch (e) {
    if (e instanceof DnsRefusalError) return { refused: e.message };
    throw e;
  }
  return checkedDocument(engine, doc, next);
}
