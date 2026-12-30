// The Found list and the up/down status (sign-off research-discovery-status; #56 and #58):
// `design_api/discovery_routes.rs` and `discovery.rs`.
//
// A source is a monitoring system a Steward lists (Zabbix, 7.0 or later), reached only by the reader,
// at an address inside a listed reading range, with a read-only API token from the vault. A sweep is
// SNMPv3 first contact across a /24 at most of a listed range: it learns which addresses answer, and
// the engine ids go to Steward › Device reading's approval list like any other first contact. The
// Found list is worked out here, in the browser, from what the server keeps: the latest device and
// MAC-and-ARP readings, the source's latest host list, and the agents a sweep found. Status is read
// from the source while a design is open; it is never stored in the design.

import { toCanonicalBytes, type CanonValue } from '../document/canon';
import { arrayOf, asRec, int, jsonObject, optInt, optStr, str } from './json';
import { signedFetch } from './signedFetch';

type Rec = Record<string, unknown>;

const SOURCES = 'monitoring sources';
const FOUND = 'found list';
const STATUS = 'status';

export const SOURCE_SYSTEMS = ['zabbix'] as const;
export type SourceSystem = (typeof SOURCE_SYSTEMS)[number];
export const SYSTEM_WORDS: Readonly<Record<SourceSystem, string>> = { zabbix: 'Zabbix' };

/** Where Zabbix's API is when the front end is installed from the packages (`/zabbix/api_jsonrpc.php`). */
export const DEFAULT_PATH = '/zabbix/api_jsonrpc.php';

export interface Source {
  id: string;
  system: SourceSystem;
  name: string;
  address: string;
  port: number;
  path: string;
  tlsName: string | null;
  ca: string | null;
  /** The vault entry holding the read-only API token. */
  login: string;
  addedBy: string;
  addedAt: number;
  /** The row was changed or put there outside Fathom: nothing is read from it, and a Steward removes it. */
  untrusted?: boolean;
}

export interface NewSource {
  name: string;
  address: string;
  port: number;
  path: string;
  tlsName: string;
  ca: string;
  login: string;
}

function org(o: string): string {
  return `/organisations/${encodeURIComponent(o)}`;
}

function body(v: CanonValue): Uint8Array {
  return toCanonicalBytes(v);
}

function parseSource(v: unknown): Source {
  const r = asRec(v, SOURCES);
  if (r.untrusted === true) {
    // Only its id and name are shown: nothing else about it is believed.
    return { id: str(r, 'id', SOURCES), system: 'zabbix', name: str(r, 'name', SOURCES), address: '', port: 0, path: '', tlsName: null, ca: null, login: '', addedBy: '', addedAt: 0, untrusted: true };
  }
  const system = str(r, 'system', SOURCES);
  return {
    id: str(r, 'id', SOURCES),
    system: (SOURCE_SYSTEMS as readonly string[]).includes(system) ? (system as SourceSystem) : 'zabbix',
    name: str(r, 'name', SOURCES),
    address: str(r, 'address', SOURCES),
    port: int(r, 'port', SOURCES),
    path: str(r, 'path', SOURCES),
    tlsName: optStr(r, 'tlsName', SOURCES),
    ca: optStr(r, 'ca', SOURCES),
    login: str(r, 'login', SOURCES),
    addedBy: str(r, 'addedBy', SOURCES),
    addedAt: int(r, 'addedAt', SOURCES),
  };
}

export function parseSources(bytes: Uint8Array): Source[] {
  return arrayOf(jsonObject(bytes, SOURCES), 'sources', SOURCES).map(parseSource);
}

export async function fetchSources(organisation: string): Promise<Source[]> {
  return parseSources(await signedFetch('GET', `${org(organisation)}/device-read/sources`));
}

/** The body a Steward sends. Empty optional fields and the defaults are left out. */
export function sourceBody(s: NewSource): Uint8Array {
  const v: Record<string, CanonValue> = { system: 'zabbix', name: s.name.trim(), address: s.address.trim(), login: s.login };
  if (s.port !== 443) v.port = s.port;
  if (s.path.trim() !== '' && s.path.trim() !== DEFAULT_PATH) v.path = s.path.trim();
  if (s.tlsName.trim() !== '') v.tlsName = s.tlsName.trim();
  if (s.ca.trim() !== '') v.ca = s.ca.trim();
  return body(v);
}

export async function addSource(organisation: string, s: NewSource): Promise<Source> {
  return parseSource(jsonObject(await signedFetch('POST', `${org(organisation)}/device-read/sources`, sourceBody(s)), SOURCES));
}

export async function removeSource(organisation: string, id: string): Promise<void> {
  await signedFetch('POST', `${org(organisation)}/device-read/sources/${encodeURIComponent(id)}/remove`, body({}));
}

export interface SweepAnswer {
  asked: number;
  answered: number;
  /** Agents not seen before: they wait on the approval list. */
  fresh: number;
}

export async function sweep(organisation: string, cidr: string): Promise<SweepAnswer> {
  const r = jsonObject(await signedFetch('POST', `${org(organisation)}/device-read/sweep`, body({ cidr: cidr.trim() })), 'sweep');
  return { asked: int(r, 'asked', 'sweep'), answered: int(r, 'answered', 'sweep'), fresh: int(r, 'fresh', 'sweep') };
}

/** A first look at a sweep's range, so a plain typo or a range too wide is caught before it is sent. */
export function sweepProblem(cidr: string): string | null {
  const t = cidr.trim();
  const m = /^([^/]+)\/(\d{1,3})$/.exec(t);
  if (t === '') return 'Type a range, such as 10.20.5.0/24.';
  if (!m) return 'Add a prefix length, such as /24.';
  const v6 = m[1]!.includes(':');
  const n = Number(m[2]);
  if (v6 ? n < 120 || n > 128 : n < 24 || n > 32) return v6 ? 'A sweep is at most a /120.' : 'A sweep is at most a /24.';
  return null;
}

// ---- The Found list ----

/** What a person chose for one find: hidden (folded away, brought back any time) or ignored (never shown again). */
export type FindDecision = 'hidden' | 'ignored';

export interface FoundChoices {
  source: string | null;
  groups: string[];
  decisions: Readonly<Record<string, FindDecision>>;
}

/** The latest readings of one drawn device: what the device said and its MAC and ARP tables. */
export interface FoundReading {
  element: string;
  device: Rec | null;
  macarp: Rec | null;
  readAt: number;
}

export interface FoundHosts {
  source: string;
  readAt: number;
  hosts: Rec[];
}

export interface SweptAgent {
  address: string;
  engineId: string;
  /** Its place on the approval list: `seen` (waiting), `approved` or `changed`. */
  state: string;
  seenAt: number;
}

export interface Found {
  readings: FoundReading[];
  hosts: FoundHosts | null;
  agents: SweptAgent[];
  sources: { id: string; name: string; system: string }[];
  choices: FoundChoices;
}

function recOrNull(v: unknown): Rec | null {
  return v != null && typeof v === 'object' && !Array.isArray(v) ? (v as Rec) : null;
}

function recs(v: unknown): Rec[] {
  return Array.isArray(v) ? v.map(recOrNull).filter((r): r is Rec => r !== null) : [];
}

export function parseFound(bytes: Uint8Array): Found {
  const r = jsonObject(bytes, FOUND);
  const h = recOrNull(r.hosts);
  const reading = h ? recOrNull(h.reading) : null;
  const c = recOrNull(r.choices) ?? {};
  const decisions: Record<string, FindDecision> = {};
  for (const [k, v] of Object.entries(recOrNull(c.decisions) ?? {})) if (v === 'hidden' || v === 'ignored') decisions[k] = v;
  return {
    readings: recs(r.readings).map((x) => ({
      element: typeof x.element === 'string' ? x.element : '',
      device: recOrNull(x.device),
      macarp: recOrNull(x.macarp),
      readAt: typeof x.readAt === 'number' ? x.readAt : 0,
    })),
    hosts:
      h && typeof h.source === 'string'
        ? { source: h.source, readAt: typeof h.readAt === 'number' ? h.readAt : 0, hosts: recs(reading?.hosts) }
        : null,
    agents: recs(r.agents).map((a) => ({
      address: typeof a.address === 'string' ? a.address : '',
      engineId: typeof a.engineId === 'string' ? a.engineId : '',
      state: typeof a.state === 'string' ? a.state : 'seen',
      seenAt: typeof a.seenAt === 'number' ? a.seenAt : 0,
    })),
    sources: recs(r.sources).map((s) => ({ id: String(s.id ?? ''), name: String(s.name ?? ''), system: String(s.system ?? '') })),
    choices: {
      source: typeof c.source === 'string' ? c.source : null,
      groups: Array.isArray(c.groups) ? c.groups.filter((g): g is string => typeof g === 'string') : [],
      decisions,
    },
  };
}

function design(o: string, d: string): string {
  return `${org(o)}/designs/${encodeURIComponent(d)}`;
}

export async function fetchFound(organisation: string, designId: string): Promise<Found> {
  return parseFound(await signedFetch('GET', `${design(organisation, designId)}/found`));
}

/** Hide, ignore, or bring back (null) one find. */
export async function decideFind(organisation: string, designId: string, key: string, decision: FindDecision | null): Promise<void> {
  await signedFetch('POST', `${design(organisation, designId)}/found/choices`, body({ key, decision }));
}

/** Which source this design reads, and which of its host groups (none: every group the token can see). */
export async function chooseSource(organisation: string, designId: string, source: string | null, groups: readonly string[]): Promise<void> {
  await signedFetch('POST', `${design(organisation, designId)}/found/choices`, body({ source, groups: [...groups] }));
}

export type SourceReadAnswer =
  | { outcome: 'read'; hosts: number; missingGroups: string[]; incomplete: boolean }
  | { outcome: 'failed'; code: string; message: string };

function failure(r: Rec, what: string): { outcome: 'failed'; code: string; message: string } {
  const f = recOrNull(r.failure) ?? {};
  return { outcome: 'failed', code: typeof f.code === 'string' ? f.code : 'failed', message: typeof f.message === 'string' ? f.message : `The ${what} did not answer.` };
}

/** Reads the design's source's host list now (Draw). */
export async function readSource(organisation: string, designId: string): Promise<SourceReadAnswer> {
  const r = jsonObject(await signedFetch('POST', `${design(organisation, designId)}/found/read`, body({})), FOUND);
  if (r.outcome !== 'read') return failure(r, 'source');
  return {
    outcome: 'read',
    hosts: Array.isArray(r.hosts) ? r.hosts.length : 0,
    missingGroups: Array.isArray(r.missingGroups) ? r.missingGroups.filter((g): g is string => typeof g === 'string') : [],
    incomplete: r.incomplete === true,
  };
}

// ---- Status ----

export interface StatusInterface {
  ip: string | null;
  dns: string | null;
  /** Zabbix `available`: 0 unknown, 1 available, 2 unavailable. */
  available: number;
  /** When it became unavailable (Unix seconds), or null. */
  since: number | null;
  error: string | null;
}

export interface StatusHost {
  hostid: string;
  host: string | null;
  name: string | null;
  monitored: boolean;
  interfaces: StatusInterface[];
}

export type StatusAnswer =
  | { outcome: 'read'; hosts: StatusHost[]; sourceName: string; system: string; readAt: number; freshForMs: number }
  | { outcome: 'failed'; code: string; message: string };

export function parseStatus(bytes: Uint8Array): StatusAnswer {
  const r = jsonObject(bytes, STATUS);
  if (!Array.isArray(r.hosts)) return failure(r, 'source');
  const s = (x: Rec, k: string) => (typeof x[k] === 'string' && (x[k] as string) !== '' ? (x[k] as string) : null);
  return {
    outcome: 'read',
    hosts: recs(r.hosts).map((h) => ({
      hostid: s(h, 'hostid') ?? '',
      host: s(h, 'host'),
      name: s(h, 'name'),
      monitored: h.monitored !== false,
      interfaces: recs(h.interfaces).map((i) => ({
        ip: s(i, 'ip'),
        dns: s(i, 'dns'),
        available: typeof i.available === 'number' ? i.available : 0,
        since: typeof i.since === 'number' && i.since > 0 ? i.since : null,
        error: s(i, 'error'),
      })),
    })),
    sourceName: typeof r.sourceName === 'string' ? r.sourceName : 'the monitor',
    system: typeof r.system === 'string' ? r.system : 'zabbix',
    readAt: optInt(r, 'readAt', STATUS) ?? Date.now(),
    freshForMs: optInt(r, 'freshForMs', STATUS) ?? 120_000,
  };
}

export async function fetchStatus(organisation: string, designId: string): Promise<StatusAnswer> {
  return parseStatus(await signedFetch('GET', `${design(organisation, designId)}/status`));
}
