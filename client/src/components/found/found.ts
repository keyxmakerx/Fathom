// The Found list (sign-off research-discovery-status, Discovery A; #56). Pure: what the server keeps
// (`api/discovery.ts`'s `Found`) and the open design in, the things the design does not have yet
// out. Nothing is scanned here and nothing is written until a person adds a find.
//
// Four places a find comes from, all already read:
// - LLDP: a neighbour a read device named that no drawn device is (by name or chassis MAC).
// - MAC and ARP tables: a switch port that learned one MAC nobody has drawn (`suggestHosts`'
//   `new` rows that are `ready`); adding it also cables it to that port, as the MAC-table card does.
// - The source (Zabbix): a host whose addresses and names match no drawn device.
// - The first-contact sweep: an address where an SNMPv3 agent answered that no drawn device has.
//
// A thing seen in several places is one find: finds are merged when they share an address or a
// MAC. A person's decision is filed under the find's key (`ip:`, then `mac:`, then `name:`) and
// found again under any of them, so a find that later gains an address keeps its decision.

import type { FindDecision, Found, FoundReading, SweptAgent } from '../../api/discovery';
import { foldIntoOneBatch } from '../../document/bulk';
import { BOX_W, pinOf } from '../../document/freeform';
import { isIpAddr } from '../../document/edit';
import { addSketchHost, devicesAt, portsWithMac, suggestHosts, type ArpRow, type MacTable } from '../../document/hosts';
import { asString, edgesIn, fieldValue, macAddress, parseNodeId, type Document } from '../../document/model';
import { sameName, shortName } from '../reading/differences';
import { macRows } from '../reading/macTable';

type Rec = Record<string, unknown>;

export type FindFrom = 'lldp' | 'mac' | 'zabbix' | 'snmp';

export const FROM_WORDS: Readonly<Record<FindFrom, string>> = {
  lldp: 'LLDP',
  mac: 'MAC table',
  zabbix: 'Zabbix',
  snmp: 'SNMP answer',
};

export interface Find {
  key: string;
  /** The name a new device gets: printable ASCII, no spaces (`Identifier`). */
  name: string;
  ip: string | null;
  mac: string | null;
  from: FindFrom[];
  /** Where each place saw it, in a few words: "core-sw1 Gi1/0/12", "group Servers". */
  seen: string[];
  /** What the source's inventory says it is, when it says: "Dell PowerEdge R650 · Ubuntu 24.04". */
  what: string | null;
  /** Found on a switch port: adding it cables it there. */
  port: { switchId: string; localPortId: string } | null;
  /** A swept agent still waiting on a Steward's approval on Device reading. */
  waiting: boolean;
  decision: FindDecision | null;
}

/** What the canvas already has, gathered once. */
interface Drawn {
  names: string[];
  doc: Document;
}

function drawn(doc: Document): Drawn {
  const names: string[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    const h = asString(fieldValue(n.fields, 'Device.hostname'));
    if (h) names.push(h);
  }
  return { names, doc };
}

function hasName(d: Drawn, name: string | null): boolean {
  return name !== null && d.names.some((h) => sameName(h, name));
}

function hasIp(d: Drawn, ip: string | null): boolean {
  return ip !== null && devicesAt(d.doc, ip).length > 0;
}

function hasMac(d: Drawn, mac: string | null): boolean {
  return mac !== null && portsWithMac(d.doc, mac).length > 0;
}

function canonMac(s: unknown): string | null {
  if (typeof s !== 'string') return null;
  try {
    return macAddress(s) as string;
  } catch {
    return null;
  }
}

function text(v: unknown): string | null {
  if (typeof v !== 'string') return null;
  const t = v.trim();
  return t === '' || t.startsWith('hex:') || t.startsWith('[withheld') ? null : t;
}

function recs(v: unknown): Rec[] {
  return Array.isArray(v) ? (v.filter((x) => x != null && typeof x === 'object' && !Array.isArray(x)) as Rec[]) : [];
}

/** A name a device can carry: printable ASCII with no spaces, at most 63 characters (one DNS label). */
export function deviceName(raw: string | null, fallback: string): string {
  const t = (raw ?? '').replace(/[^\x21-\x7e]/g, '').slice(0, 63);
  return t !== '' ? t : fallback;
}

function nameFromIp(ip: string): string {
  return `host-${ip.replace(/[.:]/g, '-')}`;
}

/** The name of a drawn device, for "seen by". */
function hostnameOf(doc: Document, id: string): string {
  const deviceId = parseNodeId(id).kind === 'Device' ? id : (edgesIn(doc, id, 'HasChassis')[0]?.from ?? id);
  const n = doc.nodes.find((x) => x.id === deviceId);
  return (n && asString(fieldValue(n.fields, 'Device.hostname'))) || 'a read device';
}

type Raw = Omit<Find, 'key' | 'decision'>;

function fromLldp(d: Drawn, r: FoundReading): Raw[] {
  const out: Raw[] = [];
  const lldp = r.device?.lldp as Rec | undefined;
  const by = hostnameOf(d.doc, r.element);
  for (const n of recs(lldp?.remote)) {
    const sys = text(n.sysName);
    const mac = canonMac(n.chassisId);
    if (sys === null && mac === null) continue;
    if (hasName(d, sys) || hasMac(d, mac)) continue;
    const short = sys !== null ? shortName(sys) : null;
    const port = text(n.portId) ?? text(n.portDesc);
    out.push({
      name: deviceName(short, mac !== null ? `host-${mac.split(':').slice(3).join('')}` : 'neighbour'),
      ip: null,
      mac,
      from: ['lldp'],
      seen: [`${by} says ${short ?? 'a neighbour'}${port ? ` (${port})` : ''}`],
      what: null,
      port: null,
      waiting: false,
    });
  }
  return out;
}

/** A kept MAC-and-ARP reading as the table and ARP rows the MAC-table card reads. */
export function tablesOf(macarp: Rec | null): { table: MacTable; arp: ArpRow[] } {
  const rows: MacTable['rows'] = [];
  for (const r of macRows(macarp).rows) {
    const mac = canonMac(r.mac);
    if (mac !== null) rows.push({ port: r.port, mac, vlan: r.vlan === null ? '' : String(r.vlan) });
  }
  const arp: ArpRow[] = [];
  for (const a of recs(macarp?.arp)) {
    const mac = canonMac(a.mac);
    const ip = text(a.ip);
    if (mac !== null && ip !== null && isIpAddr(ip) && a.type !== 'invalid') arp.push({ ip, mac });
  }
  return { table: { format: 'cisco', rows }, arp };
}

function fromMacTable(d: Drawn, r: FoundReading): Raw[] {
  if (!r.macarp) return [];
  const { table, arp } = tablesOf(r.macarp);
  const by = hostnameOf(d.doc, r.element);
  return suggestHosts(d.doc, r.element, table, arp)
    .filter((s) => s.kind === 'new' && s.state === 'ready' && s.localPortId !== null)
    .map((s) => ({
      name: s.name,
      ip: s.ip,
      mac: s.macs[0] ?? null,
      from: ['mac' as const],
      seen: [`${by} ${s.port}${s.vlan ? `, VLAN ${s.vlan}` : ''}`],
      what: null,
      port: { switchId: r.element, localPortId: s.localPortId! },
      waiting: false,
    }));
}

function inventoryWords(inv: Rec | undefined): string | null {
  if (!inv) return null;
  const hw = [text(inv.vendor), text(inv.model) ?? text(inv.hardware)].filter(Boolean).join(' ');
  const parts = [hw, text(inv.os)].filter((x): x is string => x !== null && x !== '');
  return parts.length > 0 ? parts.join(' · ') : null;
}

function fromSource(d: Drawn, hosts: Rec[]): Raw[] {
  const out: Raw[] = [];
  for (const h of hosts) {
    const ifs = recs(h.interfaces);
    const main = ifs.find((i) => i.main === 1) ?? ifs[0];
    const ips = ifs.map((i) => text(i.ip)).filter((x): x is string => x !== null && isIpAddr(x));
    const names = [text(h.host), text(h.name), ...ifs.map((i) => text(i.dns))].filter((x): x is string => x !== null);
    const inv = h.inventory as Rec | undefined;
    const mac = canonMac(inv?.macaddress_a);
    if (ips.some((ip) => hasIp(d, ip)) || names.some((n) => hasName(d, n)) || hasMac(d, mac)) continue;
    const ip = (main && text(main.ip) !== null && isIpAddr(text(main.ip)!) ? text(main.ip) : ips[0]) ?? null;
    const groups = Array.isArray(h.groups) ? h.groups.filter((g): g is string => typeof g === 'string') : [];
    const label = text(h.name) ?? text(h.host) ?? ip ?? 'a host';
    out.push({
      name: deviceName(text(h.host) ?? text(h.name), ip !== null ? nameFromIp(ip) : 'host'),
      ip,
      mac,
      from: ['zabbix'],
      seen: [`${label}${groups.length > 0 ? `, ${groups.length === 1 ? 'group' : 'groups'} ${groups.slice(0, 3).join(', ')}` : ''}${h.monitored === false ? ', not monitored' : ''}`],
      what: inventoryWords(inv),
      port: null,
      waiting: false,
    });
  }
  return out;
}

function fromSweep(d: Drawn, agents: readonly SweptAgent[]): Raw[] {
  return agents
    .filter((a) => isIpAddr(a.address) && !hasIp(d, a.address))
    .map((a) => ({
      name: nameFromIp(a.address),
      ip: a.address,
      mac: null,
      from: ['snmp' as const],
      seen: [a.state === 'seen' ? 'answered first contact; waiting on approval in Device reading' : 'answered first contact'],
      what: null,
      port: null,
      waiting: a.state === 'seen',
    }));
}

/** Which place's name wins when finds merge: the monitor's, then LLDP's, then the ARP table's. */
const NAME_RANK: Readonly<Record<FindFrom, number>> = { zabbix: 0, lldp: 1, mac: 2, snmp: 3 };

function merge(into: Raw, more: Raw): Raw {
  const better = NAME_RANK[more.from[0]!] < Math.min(...into.from.map((f) => NAME_RANK[f]));
  return {
    name: better ? more.name : into.name,
    ip: into.ip ?? more.ip,
    mac: into.mac ?? more.mac,
    from: [...new Set([...into.from, ...more.from])],
    seen: [...into.seen, ...more.seen],
    what: into.what ?? more.what,
    port: into.port ?? more.port,
    waiting: into.waiting && more.waiting,
  };
}

function keysOf(f: Pick<Raw, 'ip' | 'mac' | 'name'>): string[] {
  return [f.ip !== null ? `ip:${f.ip}` : null, f.mac !== null ? `mac:${f.mac}` : null, `name:${f.name.toLowerCase()}`].filter((k): k is string => k !== null);
}

/** Everything the design does not have yet, merged, each with the person's decision. Sorted: most places first. */
export function finds(doc: Document, found: Found): Find[] {
  const d = drawn(doc);
  const raws: Raw[] = [];
  for (const r of found.readings) raws.push(...fromLldp(d, r), ...fromMacTable(d, r));
  if (found.hosts && found.hosts.source === found.choices.source) raws.push(...fromSource(d, found.hosts.hosts));
  raws.push(...fromSweep(d, found.agents));

  const list: Raw[] = [];
  for (const r of raws) {
    const at = list.findIndex((x) => (r.ip !== null && x.ip === r.ip) || (r.mac !== null && x.mac === r.mac) || (r.ip === null && r.mac === null && x.name.toLowerCase() === r.name.toLowerCase()));
    if (at < 0) list.push(r);
    else list[at] = merge(list[at]!, r);
  }
  const out = list.map((r) => {
    const keys = keysOf(r);
    const decision = keys.map((k) => found.choices.decisions[k]).find((v) => v !== undefined) ?? null;
    return { ...r, key: keys[0]!, decision };
  });
  out.sort((a, b) => b.from.length - a.from.length || a.name.localeCompare(b.name, 'en', { numeric: true }));
  return out;
}

const GAP = 32;
const LABEL_ROOM = 200;

/** Where added finds go: a row under every box already pinned, from the left-most one; the top left on an empty canvas. */
export function foundOrigin(doc: Document): { x: number; y: number } {
  let left = Infinity;
  let bottom = -Infinity;
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Chassis') continue;
    const at = pinOf(doc, n.id);
    if (at === null) continue;
    left = Math.min(left, at.x);
    bottom = Math.max(bottom, at.y);
  }
  return Number.isFinite(left) ? { x: left, y: bottom + LABEL_ROOM } : { x: 40, y: 40 };
}

const LABEL = 'devices from Found';

/** The finds a person ticked, added as one undo step: each a sketch box in a row from `origin`, with its name, its
 * address, a port with its MAC, and its cable to the switch port it was found on. Matched again against `doc`, so a
 * find drawn since is skipped. */
export function addFinds(
  doc: Document,
  found: Found,
  keys: ReadonlySet<string>,
  origin: { x: number; y: number },
  opts?: { actor?: string; now?: number },
): Document {
  const from = doc.batches.length;
  let working = doc;
  let placed = 0;
  for (const f of finds(doc, found)) {
    if (!keys.has(f.key)) continue;
    const host = { name: f.name, ip: f.ip, mac: f.mac, cableTo: f.port?.localPortId ?? null, x: origin.x + placed * (BOX_W + GAP), y: origin.y };
    working = addSketchHost(working, host, opts).doc;
    placed += 1;
  }
  return working === doc ? doc : foldIntoOneBatch(working, from, LABEL);
}
