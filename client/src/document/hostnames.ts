// MOD-11 — public hostnames: a Hostname on the design's Site (HasHostname), what answers it (ServedBy: a Container, one
// of its PublishedPorts or a Device) and the reverse proxy in front of it (RoutedVia: a Container or a Device, with
// `tls`). One batch per call, so one undo step (ADR-0053); nothing is written on a refusal. The name is text the design
// keeps: nothing here resolves it or opens a connection to it (invariant 2).
//
// The rules that refuse a NAME (not a name at all, one label, an accent, a label or a whole name that is too long, a
// hyphen at an end) are Rust (`fathom-workspace`'s guards and the `Fqdn` scalar), reached through `checkedHostnameChange`; none is
// written again here. All this file does to a name is write it the way the scalar stores it (ASCII capitals folded
// down, spaces around it dropped) and compare it with the others the way DNS does, ignoring case. What it refuses on
// its own is only what no guard can see: a second hostname with the same name on the Site, a thing that is not in the
// design, and a hostname with nothing to answer it and no proxy, which would have nowhere to show.

import { DOCKER_PROTOCOL_NUMBERS } from './docker';
import { setFieldEntry } from './edit';
import { checkedDocument, type GuardChecker } from './guards';
import {
  asString,
  assertHand,
  boolField,
  edgesIn,
  edgesOut,
  fieldValue,
  findNode,
  formatEdgeId,
  formatNodeId,
  isWellFormedUnicode,
  parseNodeId,
  replaceEdge,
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
import { isLive, siteOrNew, tombstones } from './siteOwned';
import { newUlid } from './ulid';
import type { CanonValue } from './canon';

export const HOSTNAME_TLS = ['terminates', 'passes_through'] as const;
export type HostnameTls = (typeof HOSTNAME_TLS)[number];

/** What a row says about the proxy and the session. */
export const HOSTNAME_TLS_WORDS: Readonly<Record<HostnameTls, string>> = { terminates: 'TLS ends there', passes_through: 'TLS passes through' };

/** The one line the sign-off approved under the list. */
export const HOSTNAME_FOOTNOTE = 'Fathom stores the name only and never looks it up.';

export type HostnameRefusalCode = 'unknown-reference' | 'bad-text' | 'bad-tls' | 'duplicate-name' | 'no-anchor' | 'tls-without-proxy' | 'wrong-kind' | 'nothing-to-change';

export class HostnameRefusalError extends Error {
  readonly code: HostnameRefusalCode;
  constructor(code: HostnameRefusalCode, message: string) {
    super(message);
    this.name = 'HostnameRefusalError';
    this.code = code;
  }
}

function refuse(code: HostnameRefusalCode, message: string): never {
  throw new HostnameRefusalError(code, message);
}

// ---------------------------------------------------------------------------
// Reading

export type HostnameRefKind = 'Container' | 'PublishedPort' | 'Device';

/** A thing a hostname points at, with the words a person knows it by. */
export interface HostnameRef {
  id: string;
  kind: HostnameRefKind;
  /** "immich", "fw1", "immich port 8080→80/tcp". */
  label: string;
  /** A published port's own words, `8080→80/tcp`. */
  port?: string;
}

/** One hostname as the panel reads it. `public` is null when the design does not say. */
export interface HostnameView {
  id: string;
  name: string;
  public: boolean | null;
  note: string;
  servedBy: HostnameRef | null;
  routedVia: HostnameRef | null;
  tls: HostnameTls | null;
}

/** A container's part of the Containers section. */
export interface ContainerHostnames {
  id: string;
  name: string;
  /** Answered by the container or by one of its published ports (and, for a name nothing answers, routed through it). */
  hostnames: HostnameView[];
  /** How many names are routed through it: above zero, the container is a proxy. */
  routes: number;
  /** What a name can be answered by here: the container first, then each published port. */
  serves: HostnameRef[];
}

/** What a device's panel reads. */
export interface DeviceHostnames {
  deviceId: string;
  /** The names the device itself answers or routes. */
  own: HostnameView[];
  /** How many names are routed through the device. */
  routes: number;
  containers: ContainerHostnames[];
}

const num = (v: CanonValue | undefined): number | null => {
  if (typeof v === 'number') return v;
  if (typeof v === 'string' && v.trim() !== '' && Number.isInteger(Number(v))) return Number(v);
  return null;
};

/** `8080→80/tcp`, the way the Containers list writes a published port. */
function portLabel(n: GraphNode): string {
  const f = n.fields;
  const container = num(fieldValue(f, 'PublishedPort.container_port'));
  const host = num(fieldValue(f, 'PublishedPort.host_port'));
  const address = asString(fieldValue(f, 'PublishedPort.host_address'));
  const proto = num(fieldValue(f, 'PublishedPort.protocol'));
  const word = Object.entries(DOCKER_PROTOCOL_NUMBERS).find(([, v]) => v === proto)?.[0] ?? 'tcp';
  const from = host === null ? '' : `${address ?? ''}${address ? ':' : ''}${host}→`;
  return `${from}${container ?? '?'}/${word}`;
}

/** `RoutedVia.tls` of an edge, when it names one of the two settings. */
function tlsOf(via: GraphEdge | undefined): HostnameTls | null {
  const tls = asString(fieldValue(via?.fields ?? {}, 'RoutedVia.tls')) ?? '';
  return (HOSTNAME_TLS as readonly string[]).includes(tls) ? (tls as HostnameTls) : null;
}

function nodeKind(id: string): string | null {
  try {
    return parseNodeId(id).kind;
  } catch {
    return null;
  }
}

/** The device a Device, a Container on it or a PublishedPort of such a container stands for. */
function hostDeviceOf(doc: Document, id: string): string | undefined {
  switch (nodeKind(id)) {
    case 'Device':
      return id;
    case 'Container':
      return edgesIn(doc, id, 'HasContainer').find((e) => isLive(findNode(doc, e.from)))?.from;
    case 'PublishedPort': {
      const container = edgesIn(doc, id, 'HasPublishedPort').find((e) => isLive(findNode(doc, e.from)))?.from;
      return container === undefined ? undefined : hostDeviceOf(doc, container);
    }
    default:
      return undefined;
  }
}

const deviceLabel = (doc: Document, id: string): string => asString(fieldValue(findNode(doc, id)?.fields ?? {}, 'Device.hostname')) ?? 'an unnamed device';

function refOf(doc: Document, id: string): HostnameRef | null {
  const n = findNode(doc, id);
  const kind = nodeKind(id);
  if (!isLive(n) || n === undefined) return null;
  if (kind === 'Container') return { id, kind, label: asString(fieldValue(n.fields, 'Container.name')) ?? 'a container' };
  if (kind === 'Device') return { id, kind, label: deviceLabel(doc, id) };
  if (kind === 'PublishedPort') {
    const owner = edgesIn(doc, id, 'HasPublishedPort').find((e) => isLive(findNode(doc, e.from)))?.from;
    const name = owner === undefined ? undefined : asString(fieldValue(findNode(doc, owner)?.fields ?? {}, 'Container.name'));
    const port = portLabel(n);
    return { id, kind, label: `${name ?? 'a container'} port ${port}`, port };
  }
  return null;
}

function liveTarget(doc: Document, e: GraphEdge | undefined): HostnameRef | null {
  return e === undefined ? null : refOf(doc, e.to);
}

function viewOf(doc: Document, n: GraphNode): HostnameView {
  const served = edgesOut(doc, n.id, 'ServedBy').find((e) => isLive(findNode(doc, e.to)));
  const via = edgesOut(doc, n.id, 'RoutedVia').find((e) => isLive(findNode(doc, e.to)));
  const pub = fieldValue(n.fields, 'Hostname.public');
  return {
    id: n.id,
    name: asString(fieldValue(n.fields, 'Hostname.name')) ?? '',
    public: typeof pub === 'boolean' ? pub : null,
    note: asString(fieldValue(n.fields, 'Hostname.note')) ?? '',
    servedBy: liveTarget(doc, served),
    routedVia: liveTarget(doc, via),
    tls: tlsOf(via),
  };
}

const byName = (a: HostnameView, b: HostnameView): number => a.name.localeCompare(b.name) || a.id.localeCompare(b.id);

/** The live hostnames whose edge of `kind` points at `targetId`. */
function hostnamesPointingAt(doc: Document, targetId: string, kind: 'ServedBy' | 'RoutedVia'): GraphNode[] {
  const out: GraphNode[] = [];
  for (const e of edgesIn(doc, targetId, kind)) {
    const n = findNode(doc, e.from);
    if (n !== undefined && isLive(n)) out.push(n);
  }
  return out;
}

/** Every live hostname in the design, by name. */
export function hostnames(doc: Document): HostnameView[] {
  return doc.nodes
    .filter((n) => isLive(n) && n.id.startsWith('hostname:'))
    .map((n) => viewOf(doc, n))
    .sort(byName);
}

/** How many live names are routed through `id`. */
export function routedCount(doc: Document, id: string): number {
  return hostnamesPointingAt(doc, id, 'RoutedVia').length;
}

/** A container's names: answered by it or by one of its published ports, or answered by nothing and routed through it. */
export function containerHostnames(doc: Document, containerId: string): ContainerHostnames {
  const ports = edgesOut(doc, containerId, 'HasPublishedPort')
    .map((e) => e.to)
    .filter((id) => isLive(findNode(doc, id)));
  const found = new Map<string, GraphNode>();
  for (const id of [containerId, ...ports]) for (const n of hostnamesPointingAt(doc, id, 'ServedBy')) found.set(n.id, n);
  for (const n of hostnamesPointingAt(doc, containerId, 'RoutedVia')) {
    if (!edgesOut(doc, n.id, 'ServedBy').some((e) => isLive(findNode(doc, e.to)))) found.set(n.id, n);
  }
  const serves = [containerId, ...ports].map((id) => refOf(doc, id)).filter((r): r is HostnameRef => r !== null);
  return {
    id: containerId,
    name: refOf(doc, containerId)?.label ?? '',
    hostnames: [...found.values()].map((n) => viewOf(doc, n)).sort(byName),
    routes: routedCount(doc, containerId),
    serves,
  };
}

/** A device's panel (by the device, or by its chassis): its own names, how many it routes, and each of its containers'. */
export function hostnamesOfDevice(doc: Document, id: string): DeviceHostnames | null {
  const deviceId = id.startsWith('chassis:') ? edgesIn(doc, id, 'HasChassis').find((e) => isLive(findNode(doc, e.from)))?.from : id;
  if (deviceId === undefined || !isLive(findNode(doc, deviceId)) || nodeKind(deviceId) !== 'Device') return null;
  const own = new Map<string, GraphNode>();
  for (const kind of ['ServedBy', 'RoutedVia'] as const) for (const n of hostnamesPointingAt(doc, deviceId, kind)) own.set(n.id, n);
  const containers: ContainerHostnames[] = [];
  for (const hc of edgesOut(doc, deviceId, 'HasContainer')) {
    if (isLive(findNode(doc, hc.to))) containers.push(containerHostnames(doc, hc.to));
  }
  return {
    deviceId,
    own: [...own.values()].map((n) => viewOf(doc, n)).sort(byName),
    routes: routedCount(doc, deviceId),
    containers: containers.sort((a, b) => a.name.localeCompare(b.name)),
  };
}

/** What a proxy picker offers: every container (with its host) and every device in the design. */
export function proxyChoices(doc: Document): { containers: HostnameRef[]; devices: HostnameRef[] } {
  const containers: HostnameRef[] = [];
  const devices: HostnameRef[] = [];
  for (const n of doc.nodes) {
    if (!isLive(n)) continue;
    if (n.id.startsWith('container:')) {
      const host = hostDeviceOf(doc, n.id);
      const name = asString(fieldValue(n.fields, 'Container.name')) ?? 'a container';
      containers.push({ id: n.id, kind: 'Container', label: host === undefined ? name : `${name} on ${deviceLabel(doc, host)}` });
    } else if (n.id.startsWith('device:')) {
      devices.push({ id: n.id, kind: 'Device', label: deviceLabel(doc, n.id) });
    }
  }
  const order = (a: HostnameRef, b: HostnameRef) => a.label.localeCompare(b.label) || a.id.localeCompare(b.id);
  return { containers: containers.sort(order), devices: devices.sort(order) };
}

// ---------------------------------------------------------------------------
// Writing

/** The fields a hostname may carry. A key left out is not touched; `null` clears it (the name cannot be cleared). */
export interface HostnameFields {
  name?: string;
  public?: boolean | null;
  note?: string | null;
}

/** What a hostname points at. A key left out is not touched; `null` clears it. `tls` belongs to the proxy edge. */
export interface HostnameLinks {
  servedBy?: string | null;
  routedVia?: string | null;
  tls?: HostnameTls | null;
}

/** The name as the scalar stores it: spaces around it dropped and ASCII capitals folded down. Non-ASCII letters are
 * left as they are, for the Rust guard to refuse. */
export const storedName = (name: string): string => name.trim().replace(/[A-Z]/g, (c) => c.toLowerCase());

function encoded(fields: HostnameFields): [string, CanonValue | undefined][] {
  const out: [string, CanonValue | undefined][] = [];
  if (fields.name !== undefined) {
    if (!isWellFormedUnicode(fields.name)) refuse('bad-text', 'That name has a character that cannot be stored.');
    out.push(['Hostname.name', text(storedName(fields.name))]);
  }
  if (fields.public !== undefined) out.push(['Hostname.public', fields.public === null ? undefined : boolField(fields.public)]);
  if (fields.note !== undefined) {
    if (fields.note !== null && !isWellFormedUnicode(fields.note)) refuse('bad-text', 'That note has a character that cannot be stored.');
    out.push(['Hostname.note', fields.note === null || fields.note.trim() === '' ? undefined : text(fields.note)]);
  }
  return out;
}

function requireTarget(doc: Document, id: string, allowed: readonly HostnameRefKind[], role: string): void {
  const kind = nodeKind(id);
  if (!isLive(findNode(doc, id)) || kind === null) refuse('unknown-reference', `"${id}" is not in this document`);
  if (!(allowed as readonly (string | null)[]).includes(kind)) refuse('wrong-kind', `A ${kind} cannot be ${role}.`);
}

const SERVED_BY: readonly HostnameRefKind[] = ['Container', 'PublishedPort', 'Device'];
const ROUTED_VIA: readonly HostnameRefKind[] = ['Container', 'Device'];

/** The names already on `siteId`, as stored, with the node that holds each. */
function namesOnSite(doc: Document, siteId: string): { id: string; name: string }[] {
  const out: { id: string; name: string }[] = [];
  for (const e of edgesOut(doc, siteId, 'HasHostname')) {
    const n = findNode(doc, e.to);
    if (isLive(n) && n !== undefined) out.push({ id: n.id, name: asString(fieldValue(n.fields, 'Hostname.name')) ?? '' });
  }
  return out;
}

function refuseDuplicate(doc: Document, siteId: string, name: string, self?: string): void {
  const folded = name.toLowerCase();
  if (namesOnSite(doc, siteId).some((h) => h.id !== self && h.name.toLowerCase() === folded)) {
    refuse('duplicate-name', `This design already has a hostname "${name}". Names are the same whatever their capitals. Edit that one instead.`);
  }
}

const NO_ANCHOR = 'Say what answers this name or which proxy routes it, so it can be shown beside that.';

/** An edge from the hostname, added to `working` and `ops`; `tls` goes on a RoutedVia edge as a field of the edge. */
function link(working: Document, now: number, actor: string, ops: Op[], kind: 'ServedBy' | 'RoutedVia', from: string, to: string, tls?: HostnameTls | null): Document {
  const prov = assertHand(working, { assertedAt: now, assertedBy: actor });
  let next = prov.doc;
  const id = formatEdgeId(kind, newUlid(now));
  const fields: Record<string, FieldEntry> = {};
  const fieldOps: Op[] = [];
  if (tls != null) {
    const built = setFieldEntry(next, now, actor, id, undefined, 'RoutedVia.tls', token(tls));
    next = built.doc;
    fields['RoutedVia.tls'] = built.entry;
    fieldOps.push(built.op);
  }
  ops.push({ type: 'add_edge', edge: id, from, to, prov: prov.id }, ...fieldOps);
  return withEdge(next, { id, from, to, prov: prov.id, fields });
}

function checkTls(tls: HostnameTls | null | undefined): void {
  if (tls != null && !(HOSTNAME_TLS as readonly string[]).includes(tls)) refuse('bad-tls', `"${tls}" is not one of: the proxy ends TLS, or passes it through.`);
}

export interface AddHostnameOptions extends HostnameFields, HostnameLinks {
  name: string;
}

/** Adds a hostname on the Site of what answers it (else of the proxy, else the design's first; a design with no Site
 * gets one in the same batch). Refuses a name the Site already has, whatever its capitals. */
export function addHostname(doc: Document, opts: AddHostnameOptions, actorOpts?: Actor): Document {
  const served = opts.servedBy ?? null;
  const via = opts.routedVia ?? null;
  if (served !== null) requireTarget(doc, served, SERVED_BY, 'what answers a hostname');
  if (via !== null) requireTarget(doc, via, ROUTED_VIA, 'a proxy');
  if (served === null && via === null) refuse('no-anchor', NO_ANCHOR);
  checkTls(opts.tls);
  if (via === null && opts.tls != null) refuse('tls-without-proxy', 'TLS is a setting of the proxy: pick the proxy, or leave it unset.');
  const fields = encoded({ name: opts.name, public: opts.public, note: opts.note });
  const name = storedName(opts.name);

  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  const site = siteOrNew(doc, now, actor, ops, hostDeviceOf(doc, served ?? via!));
  let working = site.doc;
  refuseDuplicate(working, site.siteId, name);

  const existence = assertHand(working, { assertedAt: now, assertedBy: actor });
  working = existence.doc;
  const id = formatNodeId('Hostname', newUlid(now));
  const entries: Record<string, FieldEntry> = {};
  const fieldOps: Op[] = [];
  for (const [key, value] of fields) {
    if (value === undefined) continue;
    const built = setFieldEntry(working, now, actor, id, undefined, key, value);
    working = built.doc;
    entries[key] = built.entry;
    fieldOps.push(built.op);
  }
  working = withNode(working, { id, existence: existence.id, fields: entries });
  ops.push({ type: 'add_node', node: id, prov: existence.id }, ...fieldOps);

  const own = assertHand(working, { assertedAt: now, assertedBy: actor });
  const owns = formatEdgeId('HasHostname', newUlid(now));
  working = withEdge(own.doc, { id: owns, from: site.siteId, to: id, prov: own.id, fields: {} });
  ops.push({ type: 'add_edge', edge: owns, from: site.siteId, to: id, prov: own.id });

  if (served !== null) working = link(working, now, actor, ops, 'ServedBy', id, served);
  if (via !== null) working = link(working, now, actor, ops, 'RoutedVia', id, via, opts.tls);
  return withBatch(working, { id: newUlid(now), label: `add hostname ${name}`, ops });
}

/** Changes what `patch` and `links` name, and only what differs from what the hostname already holds, as one change.
 * Moving a link drops the old edge and adds the new in the same batch. */
export function updateHostname(doc: Document, id: string, patch: HostnameFields, links: HostnameLinks = {}, actorOpts?: Actor): Document {
  const node = findNode(doc, id);
  if (!isLive(node) || node === undefined || nodeKind(id) !== 'Hostname') refuse('unknown-reference', `"${id}" is not a live Hostname in this document`);
  const held = node.fields;
  const fields = encoded(patch).filter(([key, value]) => {
    const now = fieldValue(held, key);
    return value === undefined ? now !== undefined : now !== value;
  });

  const served = edgesOut(doc, id, 'ServedBy').find((e) => isLive(e) && isLive(findNode(doc, e.to)));
  const via = edgesOut(doc, id, 'RoutedVia').find((e) => isLive(e) && isLive(findNode(doc, e.to)));
  const wasTls = tlsOf(via);
  const servedTo = links.servedBy === undefined ? (served?.to ?? null) : links.servedBy;
  const viaTo = links.routedVia === undefined ? (via?.to ?? null) : links.routedVia;
  const servedMoves = servedTo !== (served?.to ?? null);
  const viaMoves = viaTo !== (via?.to ?? null);
  checkTls(links.tls);
  const tlsNow = viaMoves ? (links.tls ?? null) : links.tls === undefined ? wasTls : links.tls;
  if (viaTo === null && links.tls != null) refuse('tls-without-proxy', 'TLS is a setting of the proxy: pick the proxy, or leave it unset.');
  const tlsChanges = !viaMoves && viaTo !== null && tlsNow !== wasTls;

  if (fields.length === 0 && !servedMoves && !viaMoves && !tlsChanges) refuse('nothing-to-change', 'Nothing was changed.');
  if (servedTo === null && viaTo === null) refuse('no-anchor', NO_ANCHOR);
  if (servedMoves && servedTo !== null) requireTarget(doc, servedTo, SERVED_BY, 'what answers a hostname');
  if (viaMoves && viaTo !== null) requireTarget(doc, viaTo, ROUTED_VIA, 'a proxy');

  if (fields.some(([key]) => key === 'Hostname.name')) {
    const site = edgesIn(doc, id, 'HasHostname').find((e) => isLive(findNode(doc, e.from)));
    if (site !== undefined) refuseDuplicate(doc, site.from, storedName(patch.name ?? ''), id);
  }

  const { actor, now } = resolve(actorOpts);
  const drops = new Set<string>();
  // Every live edge goes, including one left pointing at a container that was since removed.
  if (servedMoves) for (const e of edgesOut(doc, id, 'ServedBy')) drops.add(e.id);
  if (viaMoves) for (const e of edgesOut(doc, id, 'RoutedVia')) drops.add(e.id);
  const dropped = tombstones(doc, now, actor, new Set(), drops);
  let working = dropped.doc;
  const ops: Op[] = [...dropped.ops];

  const entries: Record<string, FieldEntry> = { ...held };
  for (const [key, value] of fields) {
    const built = setFieldEntry(working, now, actor, id, entries[key], key, value);
    working = built.doc;
    entries[key] = built.entry;
    ops.push(built.op);
  }
  working = { ...working, nodes: working.nodes.map((n) => (n.id === id ? { ...n, fields: entries } : n)) };

  if (servedMoves && servedTo !== null) working = link(working, now, actor, ops, 'ServedBy', id, servedTo);
  if (viaMoves && viaTo !== null) working = link(working, now, actor, ops, 'RoutedVia', id, viaTo, tlsNow);
  if (tlsChanges && via !== undefined) {
    const built = setFieldEntry(working, now, actor, via.id, via.fields['RoutedVia.tls'], 'RoutedVia.tls', tlsNow === null ? undefined : token(tlsNow));
    working = replaceEdge(built.doc, via.id, (e) => ({ ...e, fields: { ...e.fields, 'RoutedVia.tls': built.entry } }));
    ops.push(built.op);
  }
  const name = asString(fieldValue(entries, 'Hostname.name')) ?? '';
  return withBatch(working, { id: newUlid(now), label: `set hostname ${name}`.trim(), ops });
}

/** Sets the fields `patch` names; the rest is left alone. */
export const setHostnameFields = (doc: Document, id: string, patch: HostnameFields, actorOpts?: Actor): Document => updateHostname(doc, id, patch, {}, actorOpts);

/** Sets what answers the name, or clears it (`null`; the name must keep a proxy then). */
export const setServedBy = (doc: Document, id: string, target: string | null, actorOpts?: Actor): Document => updateHostname(doc, id, {}, { servedBy: target }, actorOpts);

/** Sets the proxy in front of the name, with `tls` when given, or clears both (`null`; the name must keep what answers it). */
export const setRoutedVia = (doc: Document, id: string, proxy: string | null, tls?: HostnameTls | null, actorOpts?: Actor): Document =>
  updateHostname(doc, id, {}, { routedVia: proxy, tls }, actorOpts);

/** Sets or clears `tls` on the edge to the proxy it already has. */
export const setTls = (doc: Document, id: string, tls: HostnameTls | null, actorOpts?: Actor): Document => updateHostname(doc, id, {}, { tls }, actorOpts);

/** Removes the hostname from the design, with its links. What answered it and the proxy stay. */
export function removeHostname(doc: Document, id: string, actorOpts?: Actor): Document {
  const node = findNode(doc, id);
  if (!isLive(node) || nodeKind(id) !== 'Hostname') refuse('unknown-reference', `"${id}" is not a live Hostname in this document`);
  const { actor, now } = resolve(actorOpts);
  const edges = new Set<string>();
  for (const e of [...edgesIn(doc, id, 'HasHostname'), ...edgesOut(doc, id, 'ServedBy'), ...edgesOut(doc, id, 'RoutedVia')]) if (isLive(e)) edges.add(e.id);
  const dropped = tombstones(doc, now, actor, new Set([id]), edges);
  const name = asString(fieldValue(node!.fields, 'Hostname.name')) ?? '';
  return withBatch(dropped.doc, { id: newUlid(now), label: `remove hostname ${name}`.trim(), ops: dropped.ops });
}

// ---------------------------------------------------------------------------
// The editor's one entry: a change, checked by the Rust guards before it is applied

export type HostnameChange =
  | { kind: 'add'; fields: AddHostnameOptions }
  | { kind: 'update'; id: string; patch: HostnameFields; links: HostnameLinks }
  | { kind: 'remove'; id: string };

function applyHostnameChange(doc: Document, change: HostnameChange, actorOpts?: Actor): Document {
  switch (change.kind) {
    case 'add':
      return addHostname(doc, change.fields, actorOpts);
    case 'update':
      return updateHostname(doc, change.id, change.patch, change.links, actorOpts);
    case 'remove':
      return removeHostname(doc, change.id, actorOpts);
  }
}

/** The document with `change` made, or the words that refused it: this module's own, then every Rust guard's. The
 * engine must hold `doc` (the guards read the design the change is made to). */
export function checkedHostnameChange(engine: GuardChecker, doc: Document, change: HostnameChange, actorOpts?: Actor): { doc: Document } | { refused: string } {
  let next: Document;
  try {
    next = applyHostnameChange(doc, change, actorOpts);
  } catch (e) {
    if (e instanceof HostnameRefusalError) return { refused: e.message };
    throw e;
  }
  return checkedDocument(engine, doc, next);
}
