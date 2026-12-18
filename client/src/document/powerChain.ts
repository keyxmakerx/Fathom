// Power, followed along power cables (MOD-7, sign-off r-model-gaps, approved 2026-12-09). Schema 0.42 lets a device
// say it is a `ups` or a `pdu`; nothing else is new. A device's inlets (C14, C20, NEMA 5-15P) are cabled to someone's
// outlets (C13, C19, NEMA 5-15R): following those cables upstream gives "Powered by UPS-1 → PDU-A outlet 3", and
// following a UPS's outlets downstream gives what it feeds. Pure: read off the design alone, never stored, so a
// recabled lead is right the moment it is drawn. A chain stops at a UPS (the source), at a device that is not cabled
// on, or after a few hops, and never walks round a loop.

import { asString, edgesIn, edgesOut, fieldValue, findNode, parseNodeId, type Document, type GraphNode } from './model';

/** A device's own power inlets: the plug side. */
export const INLETS: ReadonlySet<string> = new Set(['c14', 'c20', 'nema515p']);
/** Someone's outlets: the receptacle side. */
export const OUTLETS: ReadonlySet<string> = new Set(['c13', 'c19', 'nema515r']);
/** Deeper than any real rack: UPS, PDU, a second PDU, a strip. */
const MAX_HOPS = 6;

const live = (doc: Document, id: string): GraphNode | undefined => {
  const n = findNode(doc, id);
  return n != null && n.absentSince === undefined ? n : undefined;
};

const liveEdges = <T extends { absentSince?: number }>(edges: readonly T[]): T[] => edges.filter((e) => e.absentSince === undefined);

function str(n: GraphNode | undefined, field: string): string | null {
  return n == null ? null : (asString(fieldValue(n.fields, field)) ?? null);
}

export function connectorOf(doc: Document, portId: string): string {
  return (str(live(doc, portId), 'PhysicalPort.connector') ?? '').trim().toLowerCase();
}

/** Every port a device carries: on its chassis, and in a power supply fitted in one. */
export function portsOf(doc: Document, deviceId: string): string[] {
  const out: string[] = [];
  for (const hc of liveEdges(edgesOut(doc, deviceId, 'HasChassis'))) {
    for (const hp of liveEdges(edgesOut(doc, hc.to, 'HasPort'))) out.push(hp.to);
    for (const fi of liveEdges(edgesOut(doc, hc.to, 'FittedIn'))) {
      for (const hp of liveEdges(edgesOut(doc, fi.to, 'HasPort'))) out.push(hp.to);
    }
  }
  return out.filter((id) => live(doc, id) != null);
}

/** The device a port belongs to, through its chassis or the power supply it is in. */
export function deviceOfPort(doc: Document, portId: string): string | null {
  const owner = liveEdges(edgesIn(doc, portId, 'HasPort'))[0]?.from;
  if (owner == null) return null;
  const kind = parseNodeId(owner).kind;
  const chassis = kind === 'PowerSupply' ? liveEdges(edgesIn(doc, owner, 'FittedIn'))[0]?.from : kind === 'Chassis' ? owner : undefined;
  if (chassis == null) return null;
  return liveEdges(edgesIn(doc, chassis, 'HasChassis'))[0]?.from ?? null;
}

/** The cable on a port and the port at its other end, if both are drawn. */
export function farEnd(doc: Document, portId: string): { cableId: string; farPortId: string } | null {
  const near = liveEdges(edgesIn(doc, portId, 'Terminates'))[0];
  if (near == null || live(doc, near.from) == null) return null;
  const far = liveEdges(edgesOut(doc, near.from, 'Terminates')).find((e) => e.id !== near.id && isPort(e.to) && live(doc, e.to) != null);
  return far == null ? null : { cableId: near.from, farPortId: far.to };
}

const isPort = (id: string): boolean => {
  try {
    return parseNodeId(id).kind === 'PhysicalPort';
  } catch {
    return false;
  }
};

export type PowerRole = 'ups' | 'pdu' | null;

export function powerRoleOf(doc: Document, deviceId: string): PowerRole {
  const role = str(live(doc, deviceId), 'Device.role');
  return role === 'ups' || role === 'pdu' ? role : null;
}

/** One step up a chain: the device feeding the one below, and the outlet it feeds it from. */
export interface PowerHop {
  deviceId: string;
  name: string;
  role: PowerRole;
  outlet: string;
  cableId: string;
}

/** One inlet of a device and what feeds it, nearest first. */
export interface InletFeed {
  portId: string;
  label: string;
  /** Empty when the inlet is not cabled to another device's outlet. */
  chain: PowerHop[];
  /** The UPS at the top of the chain, when it reaches one. */
  upsId: string | null;
}

export interface PowerFeed {
  inlets: InletFeed[];
  /** The UPSes this device is on, by id, in the order its inlets reach them. */
  upses: string[];
  /** single-fed: two or more inlets and one cabled; fed: every inlet cabled; unfed: none; none: no inlets drawn. */
  state: 'fed' | 'single-fed' | 'unfed' | 'none';
}

function nameOf(doc: Document, deviceId: string): string {
  return str(live(doc, deviceId), 'Device.hostname') ?? 'unnamed';
}

function labelOf(doc: Document, portId: string): string {
  return str(live(doc, portId), 'PhysicalPort.label') ?? 'outlet';
}

function inletsOf(doc: Document, deviceId: string): string[] {
  return portsOf(doc, deviceId)
    .filter((p) => INLETS.has(connectorOf(doc, p)))
    .sort((a, b) => labelOf(doc, a).localeCompare(labelOf(doc, b), undefined, { numeric: true }));
}

function outletsOf(doc: Document, deviceId: string): string[] {
  return portsOf(doc, deviceId).filter((p) => OUTLETS.has(connectorOf(doc, p)));
}

/** The chain above one inlet, nearest first. Each step goes from an inlet to the outlet feeding it; above a PDU
 * (or any box that is not a UPS) the walk carries on from that box's own first cabled inlet. */
function chainAbove(doc: Document, inletId: string, seen: Set<string>): PowerHop[] {
  const out: PowerHop[] = [];
  let at = inletId;
  for (let i = 0; i < MAX_HOPS; i++) {
    const far = farEnd(doc, at);
    if (far == null || !OUTLETS.has(connectorOf(doc, far.farPortId))) break;
    const deviceId = deviceOfPort(doc, far.farPortId);
    if (deviceId == null || seen.has(deviceId)) break;
    seen.add(deviceId);
    const role = powerRoleOf(doc, deviceId);
    out.push({ deviceId, name: nameOf(doc, deviceId), role, outlet: labelOf(doc, far.farPortId), cableId: far.cableId });
    if (role === 'ups') break;
    const next = inletsOf(doc, deviceId).find((p) => farEnd(doc, p) != null);
    if (next == null) break;
    at = next;
  }
  return out;
}

/** What feeds `deviceId`, inlet by inlet. */
export function powerFeed(doc: Document, deviceId: string): PowerFeed {
  const inlets = inletsOf(doc, deviceId).map((portId): InletFeed => {
    const chain = chainAbove(doc, portId, new Set([deviceId]));
    const top = chain[chain.length - 1];
    return { portId, label: labelOf(doc, portId), chain, upsId: top?.role === 'ups' ? top.deviceId : null };
  });
  const upses = [...new Set(inlets.flatMap((i) => (i.upsId != null ? [i.upsId] : [])))];
  const fed = inlets.filter((i) => i.chain.length > 0).length;
  const state = inlets.length === 0 ? 'none' : fed === 0 ? 'unfed' : inlets.length >= 2 && fed === 1 ? 'single-fed' : 'fed';
  return { inlets, upses, state };
}

/** A device fed from `sourceId`, and the boxes between (`via`, nearest the source first). */
export interface FedDevice {
  deviceId: string;
  name: string;
  role: PowerRole;
  outlet: string;
  via: string[];
}

/** Everything `sourceId` (a UPS or a PDU) feeds, through any PDU below it, by name. */
export function powerFeeds(doc: Document, sourceId: string): { devices: FedDevice[]; cables: string[] } {
  const devices: FedDevice[] = [];
  const cables: string[] = [];
  const seen = new Set([sourceId]);
  const walk = (from: string, via: string[], depth: number): void => {
    if (depth >= MAX_HOPS) return;
    for (const outlet of outletsOf(doc, from)) {
      const far = farEnd(doc, outlet);
      if (far == null || !INLETS.has(connectorOf(doc, far.farPortId))) continue;
      const deviceId = deviceOfPort(doc, far.farPortId);
      if (deviceId == null) continue;
      cables.push(far.cableId);
      if (seen.has(deviceId)) continue;
      seen.add(deviceId);
      const role = powerRoleOf(doc, deviceId);
      devices.push({ deviceId, name: nameOf(doc, deviceId), role, outlet: labelOf(doc, outlet), via });
      if (role !== 'ups') walk(deviceId, [...via, nameOf(doc, deviceId)], depth + 1);
    }
  };
  walk(sourceId, [], 0);
  return { devices: devices.sort((a, b) => a.name.localeCompare(b.name)), cables };
}

/** One inlet's chain as the panel says it, from the top down: `UPS-1 → PDU-A outlet 3`. */
export function chainWords(chain: readonly PowerHop[]): string {
  if (chain.length === 0) return 'not cabled to power';
  return [...chain]
    .reverse()
    .map((h, i) => (i === chain.length - 1 ? `${h.name} ${h.outlet.match(/^\d+$/) ? `outlet ${h.outlet}` : h.outlet}` : h.name))
    .join(' → ');
}

/** The summary line under Power: `On UPS-1 · single-fed`, or why it is on none. */
export function feedWords(feed: PowerFeed, names: (id: string) => string): string {
  if (feed.state === 'none') return 'No power inlets drawn';
  if (feed.state === 'unfed') return 'Not cabled to power';
  const on = feed.upses.length === 0 ? 'On no UPS' : `On ${feed.upses.map(names).join(' and ')}`;
  return feed.state === 'single-fed' ? `${on} · single-fed` : on;
}

/** The chassis to keep lit under the Power lens for a selected device: a UPS or PDU lights what it feeds, any other
 * device lights the boxes feeding it; the selected one and the power cables between stay lit too. */
export function powerLensKeys(doc: Document, deviceId: string): Set<string> {
  const devices = new Set([deviceId]);
  const cables: string[] = [];
  if (powerRoleOf(doc, deviceId) != null) {
    const fed = powerFeeds(doc, deviceId);
    fed.devices.forEach((d) => devices.add(d.deviceId));
    cables.push(...fed.cables);
  } else {
    for (const inlet of powerFeed(doc, deviceId).inlets) {
      for (const hop of inlet.chain) {
        devices.add(hop.deviceId);
        cables.push(hop.cableId);
      }
    }
  }
  const keys = new Set<string>(cables);
  for (const d of devices) {
    keys.add(d);
    for (const hc of liveEdges(edgesOut(doc, d, 'HasChassis'))) keys.add(hc.to);
  }
  return keys;
}
