// The one editor's writes (ADR-0046 §2, "the inspector on the drawing and
// the page in the inventory are one component"; UI-SPEC "The editor" and
// "Screens" — first press selects a value, second press edits it). This
// module is what a commit actually does to the graph: four fields, each one
// `Origin::Hand` batch built the same shape `commands.ts` builds (`assertHand`
// mints a fresh provenance record, `supersedes` the field's previous one when
// it had one). Nothing here reads a rendered view or touches a DOM node —
// `Editor.tsx` raises a request, `RacksPlace.tsx` calls the matching function
// below, and the new `Document` is what actually gets saved.
//
// The four fields are exactly the ones `schema/schema.yaml` declares for
// `Device` and `Chassis` that the editor exposes (CLAUDE.md rule
// 3 — a field not in `schema/` does not exist, and neither does a fifth one
// here): `Device.hostname`, `Device.role`, `Device.management_address`,
// `Chassis.serial`.

import {
  LOCAL_ACTOR,
  UnknownReferenceError,
  archiveField,
  assertHand,
  edgesIn,
  findNode,
  identifier,
  isCanonicalIpv4,
  macAddress,
  replaceNode,
  requireFieldName,
  text,
  token,
  uint,
  withBatch,
  type Batch,
  type Document,
  type FieldEntry,
  type GraphEdge,
  type Op,
} from './model';
import { newUlid } from './ulid';

interface Actor {
  actor?: string;
  now?: number;
}

function resolve(opts: Actor | undefined): { actor: string; now: number } {
  return { actor: opts?.actor ?? LOCAL_ACTOR, now: opts?.now ?? Date.now() };
}

/** Refused: the typed text does not fit the field's declared type, or (for
 * `Device.role`) is not one of the schema's own enum tokens. Never thrown
 * for an unknown element — that stays `UnknownReferenceError`, `commands.ts`'s
 * own class, reused rather than duplicated. */
export class FieldValueError extends Error {
  readonly field: string;
  readonly value: string;
  constructor(field: string, value: string, reason: string) {
    super(`${field}: "${value}" ${reason}`);
    this.name = 'FieldValueError';
    this.field = field;
    this.value = value;
  }
}

// `schema/schema.yaml`'s `Device.role` — the inline enum, verbatim, and the
// only source of what a role may say (`role`'s values ARE the enum, never a
// free string). Kept here rather than guessed from the
// wire token registry, which carries field names, not their token sets.
export const DEVICE_ROLES = [
  'firewall',
  'router',
  'switch',
  'load_balancer',
  'server',
  'access_point',
  'ups',
  'pdu',
  'other',
] as const;

export type DeviceRole = (typeof DEVICE_ROLES)[number];

export function isDeviceRole(s: string): s is DeviceRole {
  return (DEVICE_ROLES as readonly string[]).includes(s);
}

// `Device.management_address` is `IpAddr` (`schema/schema.yaml`): a literal
// address, the same shape `crates/fathom-ir/src/scalar.rs`'s `IpAddr` parses
// via Rust's own `std::net::IpAddr::from_str`. Reimplemented here only as far
// as refusing an obviously malformed address before it is ever written — the
// canonical check is the engine's, not this browser's. IPv4 uses model.ts's
// reader, which refuses leading zeros ("01.0.0.1") exactly as Rust does.
const IPV6_RE =
  /^(([0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}|([0-9a-fA-F]{1,4}:){1,7}:|([0-9a-fA-F]{1,4}:){1,6}:[0-9a-fA-F]{1,4}|([0-9a-fA-F]{1,4}:){1,5}(:[0-9a-fA-F]{1,4}){1,2}|([0-9a-fA-F]{1,4}:){1,4}(:[0-9a-fA-F]{1,4}){1,3}|([0-9a-fA-F]{1,4}:){1,3}(:[0-9a-fA-F]{1,4}){1,4}|([0-9a-fA-F]{1,4}:){1,2}(:[0-9a-fA-F]{1,4}){1,5}|[0-9a-fA-F]{1,4}:((:[0-9a-fA-F]{1,4}){1,6})|:((:[0-9a-fA-F]{1,4}){1,7}|:)|::(ffff(:0{1,4})?:)?((25[0-5]|(2[0-4]|1?\d)?\d)\.){3}(25[0-5]|(2[0-4]|1?\d)?\d)|([0-9a-fA-F]{1,4}:){1,4}:((25[0-5]|(2[0-4]|1?\d)?\d)\.){3}(25[0-5]|(2[0-4]|1?\d)?\d))$/;

export function isIpAddr(s: string): boolean {
  return isCanonicalIpv4(s) || IPV6_RE.test(s);
}

function identifierOrRefuse(field: string, value: string): FieldEntry['value'] {
  try {
    return identifier(value);
  } catch (e) {
    const reason = e instanceof Error ? e.message : 'is not a valid identifier';
    throw new FieldValueError(field, value, reason);
  }
}

/** One field's new entry plus the op that records it — `commands.ts`'s
 * `setField`, mirrored here so `edit.ts` does not reach into a sibling
 * module's private helper. ADR-0053 §2 — `existing`, when given, is archived
 * into `doc.history` first (`model.ts`'s `archiveField`), the same
 * `archive_replaced` mirror `commands.ts`'s own `setField` makes. */
export function setFieldEntry(
  working: Document,
  now: number,
  actor: string,
  elementId: string,
  existing: FieldEntry | undefined,
  key: string,
  value: FieldEntry['value'] | undefined,
): { doc: Document; entry: FieldEntry; op: Op } {
  requireFieldName(key);
  const prov = assertHand(working, { assertedAt: now, assertedBy: actor, supersedes: existing?.prov });
  const archived = existing !== undefined ? archiveField(prov.doc, elementId, key, existing) : prov.doc;
  const entry: FieldEntry =
    value === undefined ? { presence: 'absent', prov: prov.id } : { presence: 'set', prov: prov.id, value };
  return {
    doc: archived,
    entry,
    op: { type: 'set_field', element: elementId, key, presence: value === undefined ? 'absent' : 'set', prov: prov.id },
  };
}

function commitField(
  doc: Document,
  now: number,
  elementId: string,
  key: string,
  entry: FieldEntry,
  op: Op,
  label: string,
): Document {
  const working = replaceNode(doc, elementId, (n) => ({ ...n, fields: { ...n.fields, [key]: entry } }));
  const batch: Batch = { id: newUlid(now), label, ops: [op] };
  return withBatch(working, batch);
}

export type DeviceFieldKey = 'hostname' | 'role' | 'management_address' | 'os_version' | 'platform';
export type ChassisFieldKey = 'serial' | 'hostname';

/**
 * `Device.hostname` (`Identifier`), `Device.role` (the enum above) or
 * `Device.management_address` (`IpAddr`), `Device.os_version` (`OsVersion`) or `Device.platform`
 * (`PlatformId`, a key of `schema/platforms.yaml` such as `junos-srx`) on one `Device` node — pure, one
 * `Origin::Hand` batch, `value: null` clears the field (UI-SPEC "Absent is
 * drawn as absent": a cleared field is `presence: 'absent'`, never `""`).
 */
export function setDeviceField(
  doc: Document,
  deviceId: string,
  key: DeviceFieldKey,
  value: string | null,
  opts?: Actor,
): Document {
  const node = findNode(doc, deviceId);
  if (!node) throw new UnknownReferenceError(deviceId, 'Device');
  const wireKey = `Device.${key}`;

  let encoded: FieldEntry['value'] | undefined;
  if (value !== null) {
    switch (key) {
      case 'hostname':
        encoded = identifierOrRefuse(wireKey, value);
        break;
      case 'role':
        if (!isDeviceRole(value)) {
          throw new FieldValueError(wireKey, value, `is not one of: ${DEVICE_ROLES.join(', ')}`);
        }
        encoded = token(value);
        break;
      case 'management_address':
        if (!isIpAddr(value)) {
          throw new FieldValueError(wireKey, value, 'is not a valid IPv4 or IPv6 address');
        }
        encoded = text(value);
        break;
      case 'os_version':
        // `OsVersion` (scalar.rs) is the device's own version string, kept as written.
        if (value.trim() === '' || /\s/.test(value.trim())) {
          throw new FieldValueError(wireKey, value, 'is not a version (write it as the device prints it, like 21.4R3-S5)');
        }
        encoded = text(value.trim());
        break;
      case 'platform':
        // `PlatformId`: a lower-case key of schema/platforms.yaml, the same text a paste stamps.
        if (!/^[a-z0-9][a-z0-9-]*$/.test(value)) {
          throw new FieldValueError(wireKey, value, 'is not a platform id (like junos-srx)');
        }
        encoded = text(value);
        break;
    }
  }

  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, deviceId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, deviceId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/**
 * `Chassis.serial` (`Identifier`) on one `Chassis` node — the same shape as
 * `setDeviceField`, for the one Chassis field this editor exposes.
 */
export function setChassisField(
  doc: Document,
  chassisId: string,
  key: ChassisFieldKey,
  value: string | null,
  opts?: Actor,
): Document {
  const node = findNode(doc, chassisId);
  if (!node) throw new UnknownReferenceError(chassisId, 'Chassis');
  const wireKey = `Chassis.${key}`;

  const encoded: FieldEntry['value'] | undefined = value !== null ? identifierOrRefuse(wireKey, value) : undefined;

  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, chassisId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, chassisId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

export type RackFieldKey = 'row' | 'bay' | 'label';

/**
 * `Rack.row` (`Text`, ADR-0050 §2 — the room's own name for it, "Row A") or
 * `Rack.bay` (`u16`, refused below 1 — "counted left to right as seen from
 * the front, 1 first", `schema/schema.yaml`'s own doc) on one `Rack` node —
 * the same shape as `setDeviceField`/`setChassisField`.
 */
export function setRackField(
  doc: Document,
  rackId: string,
  key: RackFieldKey,
  value: string | number | null,
  opts?: Actor,
): Document {
  const node = findNode(doc, rackId);
  if (!node) throw new UnknownReferenceError(rackId, 'Rack');
  const wireKey = `Rack.${key}`;

  let encoded: FieldEntry['value'] | undefined;
  if (value !== null) {
    switch (key) {
      case 'row':
        if (typeof value !== 'string') throw new FieldValueError(wireKey, String(value), 'must be text');
        encoded = text(value);
        break;
      case 'label':
        if (typeof value !== 'string' || value.trim() === '') throw new FieldValueError(wireKey, String(value), 'must not be blank');
        encoded = text(value.trim());
        break;
      case 'bay':
        if (typeof value !== 'number' || !Number.isInteger(value)) {
          throw new FieldValueError(wireKey, String(value), 'must be a whole number');
        }
        if (value < 1) {
          throw new FieldValueError(wireKey, String(value), 'must be 1 or more (ADR-0050 §2: bays count from 1)');
        }
        encoded = uint(value, 16);
        break;
    }
  }

  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, rackId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, rackId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/** The highest unit a `MountedIn` edge's occupant reaches; an unstated height counts as 1U. */
function mountedTop(edge: GraphEdge): number {
  const read = (key: string): number | undefined => {
    const entry = edge.fields[key];
    return entry && entry.presence === 'set' && typeof entry.value === 'number' ? entry.value : undefined;
  };
  const position = read('MountedIn.position_u');
  // In the spot-unknown strip (#295): it reaches no unit, so it never holds a rack's height up.
  if (position === undefined) return 0;
  return position + (read('MountedIn.height_u') ?? 1) - 1;
}

/**
 * A rack's height in units (ADR-0060 decision 5). A height below the top of
 * anything mounted in the rack is refused, so a resize never cuts a device off.
 */
export function setRackHeight(doc: Document, rackId: string, heightU: number, opts?: Actor): Document {
  const node = findNode(doc, rackId);
  if (!node) throw new UnknownReferenceError(rackId, 'Rack');
  const wireKey = 'Rack.height_u';
  if (!Number.isInteger(heightU) || heightU < 1 || heightU > 255) {
    throw new FieldValueError(wireKey, String(heightU), 'must be a whole number from 1 to 255');
  }
  const top = Math.max(0, ...edgesIn(doc, rackId, 'MountedIn').map(mountedTop));
  if (top > heightU) {
    throw new FieldValueError(wireKey, String(heightU), `is too short: something is mounted up to U${top}`);
  }
  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, rackId, node.fields[wireKey], wireKey, uint(heightU, 8));
  return commitField(built.doc, now, rackId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

export type PassiveNodeFieldKey = 'label';

/**
 * ADR-0051 §1, `PassiveNode.label` (`Text`,
 * schema card "1") on one `PassiveNode` (a shelf, a board — anything of
 * that kind): a shelf's own editor commits its name through this, the same
 * shape as `setRackField`/`setChassisField`/`setDeviceField` above. Never a
 * device — a `PassiveNode` has no hostname (`schema/schema.yaml`'s own
 * doc), so this is a genuinely separate field from every other setter here.
 */
export function setPassiveNodeField(
  doc: Document,
  passiveNodeId: string,
  key: PassiveNodeFieldKey,
  value: string | null,
  opts?: Actor,
): Document {
  const node = findNode(doc, passiveNodeId);
  if (!node) throw new UnknownReferenceError(passiveNodeId, 'PassiveNode');
  const wireKey = `PassiveNode.${key}`;

  const encoded: FieldEntry['value'] | undefined = value !== null ? text(value) : undefined;

  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, passiveNodeId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, passiveNodeId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/** A wall, desk or ceiling's name (`Surface.label`); blank is refused, as a rack's is. */
export function setSurfaceLabel(doc: Document, surfaceId: string, value: string | null, opts?: Actor): Document {
  const node = findNode(doc, surfaceId);
  if (!node) throw new UnknownReferenceError(surfaceId, 'Surface');
  const wireKey = 'Surface.label';
  if (value === null || value.trim() === '') throw new FieldValueError(wireKey, String(value ?? ''), 'must not be blank');
  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, surfaceId, node.fields[wireKey], wireKey, text(value.trim()));
  return commitField(built.doc, now, surfaceId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/**
 * `PhysicalPort.mac` (schema 0.21, `MacAddress`) on one port: any common spelling is stored as
 * `aa:bb:cc:dd:ee:ff`; `value: null` clears it. One batch.
 */
export function setPortMac(doc: Document, portId: string, value: string | null, opts?: Actor): Document {
  const node = findNode(doc, portId);
  if (!node || node.absentSince !== undefined || !portId.startsWith('physical-port:')) throw new UnknownReferenceError(portId, 'PhysicalPort');
  const wireKey = 'PhysicalPort.mac';
  let encoded: FieldEntry['value'] | undefined;
  if (value !== null) {
    try {
      encoded = macAddress(value);
    } catch {
      throw new FieldValueError(wireKey, value, 'is not a MAC address (write it like 3c:22:fb:01:02:03)');
    }
  }
  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, portId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, portId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/** `PhysicalPort.connection_point`'s words (schema 0.43, ADR-0095 decision 8). */
export const CONNECTION_POINT_KINDS = ['customer_handoff', 'carrier_circuit', 'cross_connect', 'splice', 'our_sites'] as const;
/** A circuit id or carrier name is a short label, not a note. */
export const CONNECTION_TEXT_MAX = 120;

/**
 * A port as a connection point (schema 0.43, ADR-0095 decision 8): its kind (`connection_point`), or the circuit or
 * carrier that meets there. `value: null` or blank clears it. One batch.
 */
export function setPortConnectionField(doc: Document, portId: string, field: 'connection_point' | 'circuit' | 'carrier', value: string | null, opts?: Actor): Document {
  const node = findNode(doc, portId);
  if (!node || node.absentSince !== undefined || !portId.startsWith('physical-port:')) throw new UnknownReferenceError(portId, 'PhysicalPort');
  const wireKey = `PhysicalPort.${field}`;
  const typed = (value ?? '').trim();
  let encoded: FieldEntry['value'] | undefined;
  if (typed !== '') {
    if (field === 'connection_point') {
      if (!(CONNECTION_POINT_KINDS as readonly string[]).includes(typed)) throw new FieldValueError(wireKey, typed, `is not one of: ${CONNECTION_POINT_KINDS.join(', ')}`);
      encoded = token(typed);
    } else {
      if (typed.length > CONNECTION_TEXT_MAX) throw new FieldValueError(wireKey, typed, `is longer than ${CONNECTION_TEXT_MAX} characters`);
      encoded = text(typed);
    }
  }
  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, portId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, portId, wireKey, built.entry, built.op, `set ${wireKey}`);
}

/** The speeds a console port is set to, in bits per second: anything from 50 to 4,000,000. */
export const CONSOLE_BAUD_MIN = 50;
export const CONSOLE_BAUD_MAX = 4_000_000;

/**
 * `PhysicalPort.console_baud` (schema 0.34, ADR-0080 decision 10, `u32`): a console port's speed in
 * bits per second, typed as `9600` or `115 200`; `value: null` or blank clears it. One batch.
 */
export function setPortConsoleBaud(doc: Document, portId: string, value: string | null, opts?: Actor): Document {
  const node = findNode(doc, portId);
  if (!node || node.absentSince !== undefined || !portId.startsWith('physical-port:')) throw new UnknownReferenceError(portId, 'PhysicalPort');
  const wireKey = 'PhysicalPort.console_baud';
  const typed = (value ?? '').replace(/[\s,_]/g, '');
  let encoded: FieldEntry['value'] | undefined;
  if (typed !== '') {
    const n = /^\d+$/.test(typed) ? Number(typed) : NaN;
    if (!Number.isInteger(n) || n < CONSOLE_BAUD_MIN || n > CONSOLE_BAUD_MAX) {
      throw new FieldValueError(wireKey, value ?? '', 'is not a console speed (write it in bits per second, like 9600 or 115200)');
    }
    encoded = uint(n, 32);
  }
  const { actor, now } = resolve(opts);
  const built = setFieldEntry(doc, now, actor, portId, node.fields[wireKey], wireKey, encoded);
  return commitField(built.doc, now, portId, wireKey, built.entry, built.op, `set ${wireKey}`);
}
