// Live fact blocks (#59, sign-off d59 "Live blocks that stay current"): what a `[[facts <id>]]` line in a doc says,
// read off the design each time it is drawn, so a recabled port or a moved device is right the moment the doc opens.
// Pure. A login is said by its name and "in the vault", never by anything the vault keeps secret: the names come
// from the caller (the vault overview), and the design holds no secret to read (invariant 3).

import { thingLabel } from './docs';
import type { FactSet } from './docRefs';
import { asNumber, asString, edgesIn, edgesOut, fieldValue, findNode, parseNodeId, readPremisesFields, type Document } from './model';
import { standsAt } from './liveDoc';
import { chainWords, connectorOf, deviceOfPort, farEnd, feedWords, INLETS, OUTLETS, portsOf, powerFeed } from './powerChain';

export interface FactRow {
  label: string;
  value: string;
  /** An address or a port line: drawn in the mono face. */
  mono?: boolean;
}

export interface FactBlockView {
  /** "From the design · stays current", or "From the design · ports in use". */
  heading: string;
  rows: FactRow[];
  /** Lines left out past the cap ("… 28 more"). */
  more: number;
  /** Set when the block cannot be drawn: the thing is gone, or has no facts of this set. */
  missing?: string;
}

/** The login names on a device, or null when the vault is not open here. */
export type LoginsOf = (deviceId: string) => readonly string[] | null;

const MAX_PORT_LINES = 12;

const live = (doc: Document, id: string) => {
  const n = findNode(doc, id);
  return n && n.absentSince === undefined ? n : undefined;
};

function kindOf(id: string): string | null {
  try {
    return parseNodeId(id).kind;
  } catch {
    return null;
  }
}

function text(doc: Document, id: string, key: string): string | undefined {
  const n = live(doc, id);
  const v = n ? asString(fieldValue(n.fields, key)) : undefined;
  return v === '' ? undefined : v;
}

/** Site › row › rack, the premises and row left out when the design does not say them. */
function rackWhere(doc: Document, rackId: string): string[] {
  const parts: string[] = [];
  const premises = edgesIn(doc, rackId, 'HasRack').find((e) => e.absentSince === undefined)?.from;
  const p = premises ? live(doc, premises) : undefined;
  const site = p ? readPremisesFields(p).label : undefined;
  if (site) parts.push(site);
  const row = text(doc, rackId, 'Rack.row');
  if (row) parts.push(row);
  parts.push(text(doc, rackId, 'Rack.label') ?? 'a rack');
  return parts;
}

function deviceWhere(doc: Document, deviceId: string): string {
  const at = standsAt(doc, deviceId);
  if (at === null) return 'Not placed';
  if (at.kind === 'shelf') return `On ${at.shelf ?? 'a shelf'}`;
  return `${rackWhere(doc, at.rackId).join(' › ')}${at.u !== null ? ` · U${at.u}` : ''}`;
}

function chassisOf(doc: Document, deviceId: string): string | undefined {
  return edgesOut(doc, deviceId, 'HasChassis').find((e) => e.absentSince === undefined)?.to;
}

function powerWords(doc: Document, deviceId: string): string {
  const feed = powerFeed(doc, deviceId);
  if (feed.inlets.length === 0 || feed.inlets.every((i) => i.chain.length === 0)) return feedWords(feed, (id) => thingLabel(doc, id));
  return feed.inlets.map((i) => `${i.label} ${chainWords(i.chain)}`).join(' · ');
}

function loginWords(names: readonly string[] | null): string {
  if (names === null) return 'Kept in the vault; open the Logins tab to see them';
  if (names.length === 0) return 'None in the vault';
  return names.map((n) => `${n} (in the vault)`).join(', ');
}

function portLabel(doc: Document, portId: string): string {
  return text(doc, portId, 'PhysicalPort.label') ?? 'a port';
}

/** "Et1 → dock-01 eth0" for each cabled port that is not power, in port order. */
function portLines(doc: Document, deviceId: string): string[] {
  const lines: { label: string; line: string }[] = [];
  for (const portId of portsOf(doc, deviceId)) {
    const c = connectorOf(doc, portId);
    if (INLETS.has(c) || OUTLETS.has(c)) continue;
    const far = farEnd(doc, portId);
    if (far === null) continue;
    const farDevice = deviceOfPort(doc, far.farPortId);
    const farName = farDevice ? thingLabel(doc, farDevice) : thingLabel(doc, far.farPortId);
    const label = portLabel(doc, portId);
    lines.push({ label, line: `${label} → ${farName} ${portLabel(doc, far.farPortId)}` });
  }
  lines.sort((a, b) => a.label.localeCompare(b.label, undefined, { numeric: true }));
  return lines.map((l) => l.line);
}

function deviceBlock(doc: Document, deviceId: string, set: FactSet, logins: LoginsOf): FactBlockView {
  if (set === 'ports') {
    const all = portLines(doc, deviceId);
    const rows = all.slice(0, MAX_PORT_LINES).map((value) => ({ label: '', value, mono: true }));
    return {
      heading: 'From the design · ports in use',
      rows: rows.length > 0 ? rows : [{ label: '', value: 'No ports cabled yet' }],
      more: Math.max(0, all.length - MAX_PORT_LINES),
    };
  }
  const chassis = chassisOf(doc, deviceId);
  const model = chassis ? text(doc, chassis, 'Chassis.model') : undefined;
  const address = text(doc, deviceId, 'Device.management_address');
  return {
    heading: 'From the design · stays current',
    rows: [
      { label: 'Model', value: model ?? 'No catalogue model' },
      { label: 'Where', value: deviceWhere(doc, deviceId) },
      { label: 'Manage', value: address ?? 'No management address', mono: address !== undefined },
      { label: 'Power', value: powerWords(doc, deviceId) },
      { label: 'Logins', value: loginWords(logins(deviceId)) },
    ],
    more: 0,
  };
}

function rackBlock(doc: Document, rackId: string): FactBlockView {
  const height = asNumber(fieldValue(live(doc, rackId)!.fields, 'Rack.height_u'));
  const held = edgesIn(doc, rackId, 'MountedIn').filter((e) => e.absentSince === undefined && live(doc, e.from)).length;
  return {
    heading: 'From the design · stays current',
    rows: [
      { label: 'Where', value: rackWhere(doc, rackId).join(' › ') },
      { label: 'Height', value: height !== undefined ? `${height}U` : 'Not set' },
      { label: 'Holds', value: `${held} ${held === 1 ? 'thing' : 'things'}` },
    ],
    more: 0,
  };
}

/** The block a `[[facts <id> <set>]]` line draws as, now. */
export function factBlock(doc: Document, id: string, set: FactSet, logins: LoginsOf): FactBlockView {
  const kind = kindOf(id);
  if (!live(doc, id)) return { heading: 'From the design', rows: [], more: 0, missing: 'The thing these facts were about has been removed.' };
  if (kind === 'Device') return deviceBlock(doc, id, set, logins);
  if (kind === 'Rack' && set === 'summary') return rackBlock(doc, id);
  return { heading: 'From the design', rows: [], more: 0, missing: `Fathom keeps no live facts of this sort for ${thingLabel(doc, id)}.` };
}
