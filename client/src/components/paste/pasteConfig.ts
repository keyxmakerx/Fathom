// ADR-0061 §7 "Config paste anywhere": a pasted device config goes through the
// wasm redaction gate (CLAUDE.md rule 4, never reimplemented here), and what
// survives is read into a preview card. Nothing is stored or sent from here:
// the caller applies one of the two documents on the card, or neither.
//
// The raw text is a parameter, never a field: the preview holds only what the
// gate let through (counts by kind, never values), so closing the card leaves
// nothing to clean up.

import { addSketchPort } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { createFreeBox, foldFrom } from '../../document/freeform';
import { edgesOut, findNode, parseNodeId, type Document, type GraphNode } from '../../document/model';
import { EngineError, ERRORS, type JoinRow } from '../../engine/engine';
import { PASTE_PLATFORMS, type PastePlatform } from '../../engine/frames';
import type { Mirror } from '../../engine/mirror';
import { captureOf } from '../../document/capture';
import { jackName, tiePlan, tiePorts } from '../../document/portTies';
import { readingOf, type PasteReading } from './pasteReading';

export interface PasteInterface {
  name: string;
  addresses: string[];
}

export interface PasteMatch {
  /** The Device the paste would attach to, and its Chassis (what the canvas selects). */
  deviceId: string;
  chassisId: string | null;
  hostname: string;
  /** A device carries one capture; a second paste is refused until replace exists. */
  hasCapture: boolean;
  /** Another live device carries the same name, so nothing here can say which is meant. */
  ambiguous: boolean;
}

/** #444: an HA pair this paste is the next unit of. BIG-IP pairs are one device whose units each
 * paste their own config; a unit's paste names the pair's sync-failover group (`Device.ha_group`). */
export interface PastePair {
  deviceId: string;
  /** The group, exactly as both units name it. */
  group: string;
  /** The unit already pasted: its chassis's name, or the device's. */
  firstUnit: string;
  /** How each object of this paste stands against the pair, from the gated text only. */
  rows: JoinRow[];
  /** The design with this unit joined; null when the engine refused the join. */
  joinDoc: Document | null;
  /** This unit's new chassis, once joined. */
  chassisId: string | null;
}

/** One choice on the card. */
export type PasteChoice = 'attach' | 'add' | 'join';

export interface PastePreview {
  hostname: string;
  platform: string;
  osVersion: string | null;
  lineCount: number;
  interfaces: PasteInterface[];
  /** Static routes, firewall rules and NAT rules the paste bound (MOD-9). */
  reading: PasteReading;
  /** What the gate destroyed: how many values of each kind, never the values. */
  destroyed: { label: string; count: number }[];
  match: PasteMatch | null;
  /** The new box's Chassis. */
  addChassisId: string;
  /** The design with a new box added and the config attached to it. */
  addDoc: Document;
  /** The design with the config attached to `match`; null with no usable match. */
  attachDoc: Document | null;
  /** The HA pair this paste joins as its next unit, when there is exactly one (#444). */
  pair: PastePair | null;
}

type Actor = { actor?: string };

export { PLATFORM_WORDS } from '../../engine/frames';

/** A platform the engine can be told, or null for anything else (a hand-typed or unknown model). */
export function pastePlatform(value: string | null): PastePlatform | null {
  return (PASTE_PLATFORMS as readonly string[]).includes(value ?? '') ? (value as PastePlatform) : null;
}

const FAST = /^(xe|te|ten|sfp)/i;
const MAX_PORTS = 96;

function str(node: GraphNode, key: string): string | null {
  const e = node.fields[key];
  return e && e.presence === 'set' && typeof e.value === 'string' ? e.value : null;
}

/** Every live node reached from `fromId` by following edges outward, stopping at Device and Chassis. */
function descendants(doc: Document, fromId: string): GraphNode[] {
  const out: GraphNode[] = [];
  const seen = new Set<string>([fromId]);
  const queue = [fromId];
  while (queue.length > 0) {
    const id = queue.shift()!;
    for (const e of doc.edges) {
      if (e.from !== id || e.absentSince !== undefined || seen.has(e.to)) continue;
      const node = findNode(doc, e.to);
      if (!node || node.absentSince !== undefined) continue;
      const kind = parseNodeId(node.id).kind;
      if (kind === 'Device' || kind === 'Chassis') continue;
      seen.add(e.to);
      out.push(node);
      if (kind === 'Interface' || kind === 'LogicalUnit') queue.push(e.to);
    }
  }
  return out;
}

/** Interfaces and their addresses, as the capture bound them. */
export function interfacesOf(doc: Document, deviceId: string): PasteInterface[] {
  const result: PasteInterface[] = [];
  for (const iface of descendants(doc, deviceId)) {
    if (parseNodeId(iface.id).kind !== 'Interface') continue;
    const name = str(iface, 'Interface.name');
    if (name === null) continue;
    const addresses = descendants(doc, iface.id)
      .filter((n) => parseNodeId(n.id).kind === 'Address')
      .map((n) => str(n, 'Address.value'))
      .filter((a): a is string => a !== null);
    result.push({ name, addresses });
  }
  return result;
}

/** What the gate's `unknown` label is called on the paste card: a value the allowlist destroyed because no entry
 * describes it. It was never recognised as a secret, so the card does not call it one; it says the value was not read. */
export const OTHER_VALUES_LABEL = 'other values not read';

function countByLabel(labels: readonly string[]): { label: string; count: number }[] {
  const counts = new Map<string, number>();
  for (const l of labels) {
    const label = l === 'unknown' ? OTHER_VALUES_LABEL : l;
    counts.set(label, (counts.get(label) ?? 0) + 1);
  }
  return [...counts].map(([label, count]) => ({ label, count })).sort((a, b) => a.label.localeCompare(b.label));
}

/** One entry of the paste card's gate line: `psk ×3`, and for the values no entry describes, `191 other values not read`. */
export function destroyedText(d: { label: string; count: number }): string {
  return d.label === OTHER_VALUES_LABEL ? `${d.count} other ${d.count === 1 ? 'value' : 'values'} not read` : `${d.label} ×${d.count}`;
}

function deviceNodes(doc: Document): GraphNode[] {
  return doc.nodes.filter((n) => n.absentSince === undefined && parseNodeId(n.id).kind === 'Device');
}

/** The one live device that already carries a config and names `group` as its HA group, exactly
 * (case and partition included: a look-alike is another pair). Null for none, or for more than one. */
export function sameGroup(doc: Document, group: string): GraphNode | null {
  if (group === '') return null;
  const hits = deviceNodes(doc).filter((d) => str(d, 'Device.ha_group') === group && captureOf(doc, d.id) !== null);
  return hits.length === 1 ? hits[0] : null;
}

/** The live device already named `hostname` (case-blind), if any. */
export function sameNamed(doc: Document, hostname: string): PasteMatch | null {
  const want = hostname.trim().toLowerCase();
  if (want === '') return null;
  const hits = deviceNodes(doc).filter((d) => str(d, 'Device.hostname')?.trim().toLowerCase() === want);
  const d = hits[0];
  if (!d) return null;
  const chassis = edgesOut(doc, d.id, 'HasChassis')[0];
  return { deviceId: d.id, chassisId: chassis?.to ?? null, hostname: str(d, 'Device.hostname') ?? hostname, hasCapture: captureOf(doc, d.id) !== null, ambiguous: hits.length > 1 };
}

/** A port for each physical-looking interface, so the config's lines can light them, each tied to the interface it
 * was made for (the person confirms it with Add). */
function withPorts(doc: Document, deviceId: string, chassisId: string, names: readonly string[], platform: string | null, opts?: Actor): Document {
  let working = doc;
  const made = new Map<string, string>();
  for (const name of names) {
    if (made.size >= MAX_PORTS) break;
    if (!jackName(name, platform) || made.has(name)) continue;
    const before = new Set(working.nodes.map((n) => n.id));
    // A BIG-IP's `1.1` says nothing about the optic in it, so its connector is left unset.
    const connector = platform === 'bigip' ? undefined : FAST.test(name) ? 'sfp_plus' : 'rj45';
    working = addSketchPort(working, chassisId, { label: name, ...(connector ? { connector } : {}), face: 'front' }, opts);
    const port = working.nodes.find((n) => !before.has(n.id) && parseNodeId(n.id).kind === 'PhysicalPort');
    if (port) made.set(name, port.id);
  }
  const pairs = (tiePlan(working, deviceId, [])?.rows ?? [])
    .filter((r) => made.has(r.name))
    .map((r) => ({ interfaceId: r.interfaceId, portId: made.get(r.name)! }));
  return pairs.length > 0 ? tiePorts(working, deviceId, pairs, opts) : working;
}

/**
 * Runs `text` through the gate and reads the result. `at` is where a new box
 * would sit. Throws what the engine refuses with; the caller words it with
 * `refusalSentence`. Leaves the module holding a scratch design, so the
 * caller must treat it as stale afterwards.
 */
export function previewPaste(
  mirror: Mirror,
  doc: Document,
  text: string,
  at: { x: number; y: number },
  opts?: Actor,
  platform?: PastePlatform,
): PastePreview {
  const made = createFreeBox(doc, { ...opts, x: at.x, y: at.y });
  const device = made.deviceId;
  mirror.load(made.doc);
  const { doc: parsed, result } = mirror.pasteInto(device, text, platform, opts?.actor);

  const interfaces = interfacesOf(parsed, device);
  const reading = readingOf(parsed, made.doc);
  const node = findNode(parsed, device);
  const hostname = (node && str(node, 'Device.hostname')) ?? result.summary.hostname;
  let addDoc = parsed;
  if (hostname !== '' && (node === undefined || str(node, 'Device.hostname') === null)) {
    addDoc = setDeviceField(addDoc, device, 'hostname', hostname, opts);
  }
  addDoc = withPorts(addDoc, device, made.chassisId, interfaces.map((i) => i.name), result.summary.platform ?? null, opts);
  addDoc = foldFrom(addDoc, doc.batches.length);

  const match = sameNamed(doc, hostname);
  let attachDoc: Document | null = null;
  if (match !== null && !match.hasCapture && !match.ambiguous) {
    mirror.load(doc);
    // A paste into a device reads as that device's own platform when it has one.
    attachDoc = mirror.pasteInto(match.deviceId, text, devicePlatform(doc, match.deviceId) ?? platform, opts?.actor).doc;
  }
  const pair = pairOf(mirror, doc, node ? str(node, 'Device.ha_group') : null, text, platform, opts);

  return {
    hostname,
    platform: result.summary.platform,
    osVersion: node ? str(node, 'Device.os_version') : null,
    lineCount: result.lines.length,
    interfaces,
    reading,
    destroyed: countByLabel(result.drops.map((d) => d.label)),
    match,
    addChassisId: made.chassisId,
    addDoc,
    attachDoc,
    pair,
  };
}

/** The pair a unit's paste joins, read by the engine's own join (the same gate runs on the text again,
 * exactly as on the first reading). Null when the paste names no group, no one pair holds it, or the
 * engine refuses. */
function pairOf(
  mirror: Mirror,
  doc: Document,
  group: string | null,
  text: string,
  platform: PastePlatform | undefined,
  opts?: Actor,
): PastePair | null {
  if (group === null) return null;
  const device = sameGroup(doc, group);
  if (device === null) return null;
  const chassis = edgesOut(doc, device.id, 'HasChassis')
    .map((e) => findNode(doc, e.to))
    .filter((c): c is GraphNode => c !== undefined && c.absentSince === undefined);
  const firstUnit = chassis.map((c) => str(c, 'Chassis.hostname')).find((n): n is string => n !== null) ?? str(device, 'Device.hostname') ?? '';
  mirror.load(doc);
  try {
    const { doc: joined, result } = mirror.pasteInto(device.id, text, devicePlatform(doc, device.id) ?? platform, opts?.actor);
    const before = new Set(chassis.map((c) => c.id));
    const made = edgesOut(joined, device.id, 'HasChassis').find((e) => !before.has(e.to));
    return { deviceId: device.id, group, firstUnit, rows: result.join, joinDoc: joined, chassisId: made?.to ?? null };
  } catch (e) {
    if (e instanceof EngineError) return null;
    throw e;
  }
}

/** A config is several lines; one pasted word or sentence is left alone. */
export function worthReading(text: string): boolean {
  return text.trim().includes('\n');
}

/** The platform a placed device already carries, when the engine knows it. */
export function devicePlatform(doc: Document, deviceId: string): PastePlatform | null {
  const node = findNode(doc, deviceId);
  return node ? pastePlatform(str(node, 'Device.platform')) : null;
}

/** The platforms to offer when the engine could not tell, from an `ERR_PLATFORM_CHOICE` refusal; null for any other error. */
export function platformChoices(error: unknown): PastePlatform[] | null {
  if (!(error instanceof EngineError) || error.code !== ERRORS.ERR_PLATFORM_CHOICE) return null;
  const named = error.detail.split(',').filter((p): p is PastePlatform => pastePlatform(p) !== null);
  return named.length > 1 ? named : null;
}
