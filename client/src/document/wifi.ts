// MOD-10 — Wi-Fi networks: a WifiNetwork on the design's Site (HasWifiNetwork), the access points that broadcast it
// (Broadcasts, Device to network). One batch per call, so one undo step (ADR-0053); nothing is written on a refusal.
// There is no passphrase here and no field to hold one (ADR-0042): it belongs in the vault. The rules that refuse a
// WRITE (the SSID's 32 octets and not blank) are Rust guards, reached through `checkedWifiChange`; none is repeated
// here. What this file refuses is only what no guard can see: a command with nothing to act on.

import { changeOf } from './change';
import { setFieldEntry } from './edit';
import { guardRefusals, guardWords, type GuardChecker } from './guards';
import {
  asNumber,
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
  text,
  token,
  vlanId,
  withBatch,
  withEdge,
  withNode,
  type Document,
  type FieldEntry,
  type GraphNode,
  type Op,
} from './model';
import { resolve, type Actor } from './networks';
import { newUlid } from './ulid';
import type { CanonValue } from './canon';

export const WIFI_BANDS = ['ghz24', 'ghz5', 'ghz6'] as const;
export type WifiBand = (typeof WIFI_BANDS)[number];

export const WIFI_SECURITY = ['open', 'owe', 'wpa2_personal', 'wpa3_personal', 'wpa2_wpa3_personal', 'wpa2_enterprise', 'wpa3_enterprise'] as const;
export type WifiSecurity = (typeof WIFI_SECURITY)[number];

/** The words a person reads for each band and mode. */
export const WIFI_BAND_WORDS: Readonly<Record<WifiBand, string>> = { ghz24: '2.4 GHz', ghz5: '5 GHz', ghz6: '6 GHz' };
export const WIFI_SECURITY_WORDS: Readonly<Record<WifiSecurity, string>> = {
  open: 'Open',
  owe: 'Enhanced Open (OWE)',
  wpa2_personal: 'WPA2 personal',
  wpa3_personal: 'WPA3 personal',
  wpa2_wpa3_personal: 'WPA2/WPA3 personal',
  wpa2_enterprise: 'WPA2 enterprise',
  wpa3_enterprise: 'WPA3 enterprise',
};

/** The bands as words ("2.4, 5 GHz"); empty when none is stated. */
export function bandsWords(bands: readonly string[]): string {
  const known = WIFI_BANDS.filter((b) => bands.includes(b));
  if (known.length === 0) return '';
  return `${known.map((b) => WIFI_BAND_WORDS[b].replace(' GHz', '')).join(', ')} GHz`;
}

export type WifiRefusalCode = 'unknown-reference' | 'bad-text' | 'bad-vlan' | 'bad-band' | 'bad-security' | 'duplicate-ssid' | 'already-broadcasting' | 'not-broadcasting' | 'nothing-to-change';

export class WifiRefusalError extends Error {
  readonly code: WifiRefusalCode;
  constructor(code: WifiRefusalCode, message: string) {
    super(message);
    this.name = 'WifiRefusalError';
    this.code = code;
  }
}

function refuse(code: WifiRefusalCode, message: string): never {
  throw new WifiRefusalError(code, message);
}

// ---------------------------------------------------------------------------
// Reading

/** One network as the panel and the tab read it. `vlan` is the VLAN number, or null when none is stated. */
export interface WifiView {
  id: string;
  ssid: string;
  vlan: number | null;
  bands: WifiBand[];
  security: WifiSecurity | null;
  hidden: boolean;
  note: string;
  /** The live devices that broadcast it. */
  deviceIds: string[];
}

const isLive = (n: { absentSince?: number } | undefined): boolean => n !== undefined && n.absentSince === undefined;

function viewOf(doc: Document, n: GraphNode): WifiView {
  const f = n.fields;
  const vlan = fieldValue(f, 'WifiNetwork.vlan_id');
  const bands = fieldValue(f, 'WifiNetwork.bands');
  const security = asString(fieldValue(f, 'WifiNetwork.security'));
  return {
    id: n.id,
    ssid: asString(fieldValue(f, 'WifiNetwork.ssid')) ?? '',
    // `VlanId` travels as its decimal text.
    vlan: typeof vlan === 'string' ? Number(vlan) : (asNumber(vlan) ?? null),
    bands: Array.isArray(bands) ? WIFI_BANDS.filter((b) => bands.includes(b)) : [],
    security: (WIFI_SECURITY as readonly string[]).includes(security ?? '') ? (security as WifiSecurity) : null,
    hidden: fieldValue(f, 'WifiNetwork.hidden') === true,
    note: asString(fieldValue(f, 'WifiNetwork.note')) ?? '',
    deviceIds: edgesIn(doc, n.id, 'Broadcasts')
      .filter((e) => isLive(e) && isLive(findNode(doc, e.from)))
      .map((e) => e.from),
  };
}

/** Every live network in the design, by name. */
export function wifiNetworks(doc: Document): WifiView[] {
  return doc.nodes
    .filter((n) => isLive(n) && n.id.startsWith('wifi-network:'))
    .map((n) => viewOf(doc, n))
    .sort((a, b) => a.ssid.localeCompare(b.ssid) || a.id.localeCompare(b.id));
}

/** What a device's Wi-Fi section reads (MOD-10): every network in the design, and which of them this device
 * broadcasts. `deviceId` is the device, even when asked for by its chassis. */
export interface DeviceWifi {
  deviceId: string;
  role: string | null;
  networks: (WifiView & { here: boolean })[];
}

export function wifiOfDevice(doc: Document, id: string): DeviceWifi | null {
  const deviceId = id.startsWith('chassis:') ? edgesIn(doc, id, 'HasChassis').find((e) => isLive(e))?.from : id;
  const device = deviceId === undefined ? undefined : findNode(doc, deviceId);
  if (deviceId === undefined || !isLive(device) || parseNodeId(deviceId).kind !== 'Device') return null;
  const here = broadcastsOf(doc, deviceId);
  return {
    deviceId,
    role: asString(fieldValue(device!.fields, 'Device.role')) ?? null,
    networks: wifiNetworks(doc).map((w) => ({ ...w, here: here.has(w.id) })),
  };
}

/** The networks `deviceId` broadcasts, by network id. */
export function broadcastsOf(doc: Document, deviceId: string): Set<string> {
  const out = new Set<string>();
  for (const e of edgesOut(doc, deviceId, 'Broadcasts')) if (isLive(e) && isLive(findNode(doc, e.to))) out.add(e.to);
  return out;
}

// ---------------------------------------------------------------------------
// Writing

/** The fields a network may carry. A key left out is not touched; `null` clears it. */
export interface WifiPatch {
  ssid?: string;
  bands?: readonly string[] | null;
  vlan?: number | null;
  security?: string | null;
  hidden?: boolean | null;
  note?: string | null;
}

/** What `WifiPatch` names, as a field key and an encoded value; undefined clears. */
function encoded(patch: WifiPatch): [string, CanonValue | undefined][] {
  const out: [string, CanonValue | undefined][] = [];
  if (patch.ssid !== undefined) {
    if (!isWellFormedUnicode(patch.ssid)) refuse('bad-text', 'That name has a character that cannot be stored.');
    out.push(['WifiNetwork.ssid', text(patch.ssid)]);
  }
  if (patch.bands !== undefined) {
    const bad = (patch.bands ?? []).find((b) => !(WIFI_BANDS as readonly string[]).includes(b));
    if (bad !== undefined) refuse('bad-band', `"${bad}" is not a band: 2.4, 5 or 6 GHz.`);
    const kept = WIFI_BANDS.filter((b) => (patch.bands ?? []).includes(b));
    out.push(['WifiNetwork.bands', kept.length === 0 ? undefined : kept.map((b) => token(b))]);
  }
  if (patch.vlan !== undefined) {
    if (patch.vlan === null) out.push(['WifiNetwork.vlan_id', undefined]);
    else {
      try {
        out.push(['WifiNetwork.vlan_id', vlanId(patch.vlan)]);
      } catch {
        refuse('bad-vlan', 'A VLAN number is a whole number from 1 to 4094.');
      }
    }
  }
  if (patch.security !== undefined) {
    if (patch.security !== null && !(WIFI_SECURITY as readonly string[]).includes(patch.security)) {
      refuse('bad-security', `"${patch.security}" is not a way to secure a network.`);
    }
    out.push(['WifiNetwork.security', patch.security === null ? undefined : token(patch.security)]);
  }
  if (patch.hidden !== undefined) out.push(['WifiNetwork.hidden', patch.hidden === null ? undefined : boolField(patch.hidden)]);
  if (patch.note !== undefined) {
    if (patch.note !== null && !isWellFormedUnicode(patch.note)) refuse('bad-text', 'That note has a character that cannot be stored.');
    out.push(['WifiNetwork.note', patch.note === null || patch.note.trim() === '' ? undefined : text(patch.note)]);
  }
  return out;
}

function requireLive(doc: Document, id: string, kind: 'Device' | 'WifiNetwork'): void {
  const n = findNode(doc, id);
  if (!isLive(n) || parseNodeId(id).kind !== kind) refuse('unknown-reference', `"${id}" is not a live ${kind} in this document`);
}

/** The Site a new network belongs to: the device's own, else the design's first, else a new one in the same batch. */
function siteFor(doc: Document, deviceId: string | undefined): string | undefined {
  const own = deviceId === undefined ? undefined : edgesIn(doc, deviceId, 'HasDevice').find((e) => isLive(e) && isLive(findNode(doc, e.from)));
  if (own !== undefined) return own.from;
  return doc.nodes.find((n) => isLive(n) && n.id.startsWith('site:'))?.id;
}

function tombstones(doc: Document, now: number, actor: string, nodes: Set<string>, edges: Set<string>): { doc: Document; ops: Op[] } {
  const working: Document = {
    ...doc,
    nodes: doc.nodes.map((n) => (nodes.has(n.id) ? { ...n, absentSince: now } : n)),
    edges: doc.edges.map((e) => (edges.has(e.id) ? { ...e, absentSince: now } : e)),
  };
  return { doc: working, ops: [...nodes, ...edges].map((element): Op => ({ type: 'tombstone', element, at: now, by: actor })) };
}

/** A Broadcasts edge from `deviceId` to `networkId`, added to `working` and `ops`. */
function link(working: Document, now: number, actor: string, ops: Op[], deviceId: string, networkId: string): Document {
  const prov = assertHand(working, { assertedAt: now, assertedBy: actor });
  const id = formatEdgeId('Broadcasts', newUlid(now));
  ops.push({ type: 'add_edge', edge: id, from: deviceId, to: networkId, prov: prov.id });
  return withEdge(prov.doc, { id, from: deviceId, to: networkId, prov: prov.id, fields: {} });
}

export interface AddWifiOptions extends WifiPatch {
  ssid: string;
  /** The access point that broadcasts it from the start, in the same undo step. */
  broadcastFrom?: string;
}

/** Adds a network on the design's Site, and links it from `broadcastFrom` when given. Refuses a name this design
 * already has: pick that network instead. A design with no Site gets one in the same batch. */
export function addWifiNetwork(doc: Document, opts: AddWifiOptions, actorOpts?: Actor): Document {
  if (opts.broadcastFrom !== undefined) requireLive(doc, opts.broadcastFrom, 'Device');
  const fields = encoded(opts);
  if (wifiNetworks(doc).some((w) => w.ssid === opts.ssid)) {
    refuse('duplicate-ssid', `This design already has a network named "${opts.ssid}". Choose it from the list instead.`);
  }
  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  let working = doc;

  let siteId = siteFor(doc, opts.broadcastFrom);
  if (siteId === undefined) {
    const existence = assertHand(working, { assertedAt: now, assertedBy: actor });
    siteId = formatNodeId('Site', newUlid(now));
    const name = setFieldEntry(existence.doc, now, actor, siteId, undefined, 'Site.name', text('Site'));
    working = withNode(name.doc, { id: siteId, existence: existence.id, fields: { 'Site.name': name.entry } });
    ops.push({ type: 'add_node', node: siteId, prov: existence.id }, name.op);
  }

  const existence = assertHand(working, { assertedAt: now, assertedBy: actor });
  working = existence.doc;
  const id = formatNodeId('WifiNetwork', newUlid(now));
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
  const owns = formatEdgeId('HasWifiNetwork', newUlid(now));
  working = withEdge(own.doc, { id: owns, from: siteId, to: id, prov: own.id, fields: {} });
  ops.push({ type: 'add_edge', edge: owns, from: siteId, to: id, prov: own.id });

  if (opts.broadcastFrom !== undefined) working = link(working, now, actor, ops, opts.broadcastFrom, id);
  return withBatch(working, { id: newUlid(now), label: `add Wi-Fi network ${opts.ssid}`, ops });
}

/** Sets or clears the fields `patch` names, as one change. A name another network here already has is refused. */
export function setWifiFields(doc: Document, networkId: string, patch: WifiPatch, actorOpts?: Actor): Document {
  requireLive(doc, networkId, 'WifiNetwork');
  const held = findNode(doc, networkId)!.fields;
  // Clearing what is already clear writes nothing.
  const fields = encoded(patch).filter(([key, value]) => value !== undefined || fieldValue(held, key) !== undefined);
  if (fields.length === 0) refuse('nothing-to-change', 'Nothing was changed.');
  if (patch.ssid !== undefined && wifiNetworks(doc).some((w) => w.id !== networkId && w.ssid === patch.ssid)) {
    refuse('duplicate-ssid', `This design already has a network named "${patch.ssid}".`);
  }
  const { actor, now } = resolve(actorOpts);
  let working = doc;
  const entries: Record<string, FieldEntry> = { ...held };
  const ops: Op[] = [];
  for (const [key, value] of fields) {
    const built = setFieldEntry(working, now, actor, networkId, entries[key], key, value);
    working = built.doc;
    entries[key] = built.entry;
    ops.push(built.op);
  }
  working = { ...working, nodes: working.nodes.map((n) => (n.id === networkId ? { ...n, fields: entries } : n)) };
  const label = `set Wi-Fi network ${asString(fieldValue(entries, 'WifiNetwork.ssid')) ?? ''}`.trim();
  return withBatch(working, { id: newUlid(now), label, ops });
}

/** Removes the network from the design, and with it every access point's link to it. The access points stay. */
export function removeWifiNetwork(doc: Document, networkId: string, actorOpts?: Actor): Document {
  requireLive(doc, networkId, 'WifiNetwork');
  const { actor, now } = resolve(actorOpts);
  const edges = new Set<string>();
  for (const e of [...edgesIn(doc, networkId, 'HasWifiNetwork'), ...edgesIn(doc, networkId, 'Broadcasts')]) if (isLive(e)) edges.add(e.id);
  const dropped = tombstones(doc, now, actor, new Set([networkId]), edges);
  return withBatch(dropped.doc, { id: newUlid(now), label: 'remove Wi-Fi network', ops: dropped.ops });
}

/** `deviceId` starts broadcasting `networkId`. */
export function broadcastWifi(doc: Document, deviceId: string, networkId: string, actorOpts?: Actor): Document {
  requireLive(doc, deviceId, 'Device');
  requireLive(doc, networkId, 'WifiNetwork');
  if (broadcastsOf(doc, deviceId).has(networkId)) refuse('already-broadcasting', 'That device already broadcasts this network.');
  const { actor, now } = resolve(actorOpts);
  const ops: Op[] = [];
  const working = link(doc, now, actor, ops, deviceId, networkId);
  return withBatch(working, { id: newUlid(now), label: 'broadcast Wi-Fi network', ops });
}

/** `deviceId` stops broadcasting `networkId`; the network stays in the design. */
export function stopBroadcasting(doc: Document, deviceId: string, networkId: string, actorOpts?: Actor): Document {
  const edges = edgesOut(doc, deviceId, 'Broadcasts').filter((e) => isLive(e) && e.to === networkId);
  if (edges.length === 0) refuse('not-broadcasting', 'That device does not broadcast this network.');
  const { actor, now } = resolve(actorOpts);
  const dropped = tombstones(doc, now, actor, new Set(), new Set(edges.map((e) => e.id)));
  return withBatch(dropped.doc, { id: newUlid(now), label: 'stop broadcasting Wi-Fi network', ops: dropped.ops });
}

// ---------------------------------------------------------------------------
// The editor's one entry: a change, checked by the Rust guards before it is applied

export type WifiChange =
  | { kind: 'add'; deviceId: string; fields: WifiPatch & { ssid: string } }
  | { kind: 'set'; id: string; patch: WifiPatch }
  | { kind: 'remove'; id: string }
  | { kind: 'broadcast'; deviceId: string; id: string }
  | { kind: 'stop'; deviceId: string; id: string };

function applyWifiChange(doc: Document, change: WifiChange, actorOpts?: Actor): Document {
  switch (change.kind) {
    case 'add':
      return addWifiNetwork(doc, { ...change.fields, broadcastFrom: change.deviceId }, actorOpts);
    case 'set':
      return setWifiFields(doc, change.id, change.patch, actorOpts);
    case 'remove':
      return removeWifiNetwork(doc, change.id, actorOpts);
    case 'broadcast':
      return broadcastWifi(doc, change.deviceId, change.id, actorOpts);
    case 'stop':
      return stopBroadcasting(doc, change.deviceId, change.id, actorOpts);
  }
}

/** The document with `change` made, or the words that refused it: this module's own, then every Rust guard's. The
 * engine must hold `doc` (the guards read the design the change is made to). */
export function checkedWifiChange(engine: GuardChecker, doc: Document, change: WifiChange, actorOpts?: Actor): { doc: Document } | { refused: string } {
  let next: Document;
  try {
    next = applyWifiChange(doc, change, actorOpts);
  } catch (e) {
    if (e instanceof WifiRefusalError) return { refused: e.message };
    throw e;
  }
  const refusals = guardRefusals(engine, changeOf(doc, next));
  return refusals.length === 0 ? { doc: next } : { refused: guardWords(refusals) };
}
