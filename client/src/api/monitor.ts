// Prometheus and Alertmanager a Steward lets Fathom read (ADR-0115; `design_api/monitor_routes.rs` and
// `monitor_read.rs`). Fathom reads them and keeps nothing: what is up and what is firing is asked while a design is
// open, held two minutes on the server, and never written down. First contact ("Look") sends no credential and shows
// the one certificate; a Steward types its last 16 hex characters before any login is sent.

import { toCanonicalBytes, type CanonValue } from '../document/canon';
import { arrayOf, asRec, int, jsonObject, optInt, optStr, str } from './json';
import { signedFetch } from './signedFetch';

const SOURCES = 'monitoring sources';
const READING = 'monitoring reading';

export type MonitorSystem = 'prometheus' | 'alertmanager';
export type MonitorAuth = 'none' | 'bearer' | 'basic';

export const MONITOR_WORDS: Readonly<Record<MonitorSystem, string>> = { prometheus: 'Prometheus', alertmanager: 'Alertmanager' };

export interface MonitorSource {
  id: string;
  system: MonitorSystem;
  name: string;
  address: string;
  port: number;
  tlsName: string | null;
  auth: MonitorAuth;
  login: string | null;
  /** The pinned certificate's SHA-256, or ''. */
  confirmed: string;
  /** The certificate the last Look showed, or ''. */
  learned: string;
  /** The Prometheus jobs counted as reachability. */
  jobs: string[];
  addedBy: string;
  addedAt: number;
}

export interface NewMonitorSource {
  system: MonitorSystem;
  name: string;
  address: string;
  port: string;
  tlsName: string;
  auth: MonitorAuth;
  login: string;
}

const org = (o: string) => `/organisations/${encodeURIComponent(o)}/monitor`;
const one = (o: string, id: string) => `${org(o)}/sources/${encodeURIComponent(id)}`;
const body = (v: CanonValue) => toCanonicalBytes(v);

export function parseSource(v: unknown): MonitorSource {
  const r = asRec(v, SOURCES);
  const system = str(r, 'system', SOURCES);
  const auth = str(r, 'auth', SOURCES);
  return {
    id: str(r, 'id', SOURCES),
    system: system === 'alertmanager' ? 'alertmanager' : 'prometheus',
    name: str(r, 'name', SOURCES),
    address: str(r, 'address', SOURCES),
    port: int(r, 'port', SOURCES),
    tlsName: optStr(r, 'tlsName', SOURCES),
    auth: auth === 'bearer' || auth === 'basic' ? auth : 'none',
    login: optStr(r, 'login', SOURCES),
    confirmed: typeof r.confirmed === 'string' ? r.confirmed : '',
    learned: typeof r.learned === 'string' ? r.learned : '',
    jobs: Array.isArray(r.jobs) ? r.jobs.filter((j): j is string => typeof j === 'string') : [],
    addedBy: str(r, 'addedBy', SOURCES),
    addedAt: int(r, 'addedAt', SOURCES),
  };
}

export async function fetchMonitorSources(organisation: string): Promise<MonitorSource[]> {
  return arrayOf(jsonObject(await signedFetch('GET', org(organisation)), SOURCES), 'sources', SOURCES).map(parseSource);
}

/** What a Steward sends: what is the default is left out, and a source with no sign-in has no login. */
export function sourceBody(s: NewMonitorSource): Uint8Array {
  const v: Record<string, CanonValue> = { name: s.name.trim(), system: s.system, address: s.address.trim() };
  if (s.port.trim() !== '') v.port = Number(s.port.trim());
  if (s.tlsName.trim() !== '') v.tlsName = s.tlsName.trim().toLowerCase();
  if (s.auth !== 'none') {
    v.auth = s.auth;
    v.login = s.login;
  }
  return body(v);
}

export async function addMonitorSource(organisation: string, s: NewMonitorSource): Promise<MonitorSource> {
  return parseSource(jsonObject(await signedFetch('POST', `${org(organisation)}/sources`, sourceBody(s)), SOURCES));
}

export async function removeMonitorSource(organisation: string, id: string): Promise<void> {
  await signedFetch('POST', `${one(organisation, id)}/remove`, body({}));
}

export interface Failure {
  code: string;
  message: string;
}

function parseFailure(v: unknown): Failure | null {
  if (v == null || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, unknown>;
  return { code: typeof r.code === 'string' ? r.code : 'failed', message: typeof r.message === 'string' ? r.message : 'The read failed.' };
}

export interface LookAnswer {
  outcome: 'learned' | 'failed';
  certificate: string | null;
  failure: Failure | null;
}

export async function lookAtSource(organisation: string, id: string): Promise<LookAnswer> {
  const r = jsonObject(await signedFetch('POST', `${one(organisation, id)}/learn`, body({})), READING);
  return { outcome: r.outcome === 'learned' ? 'learned' : 'failed', certificate: typeof r.certificate === 'string' ? r.certificate : null, failure: parseFailure(r.failure) };
}

/** Pins the certificate whose last 16 hex characters are typed. */
export async function pinCertificate(organisation: string, id: string, key: string): Promise<MonitorSource> {
  return parseSource(jsonObject(await signedFetch('POST', `${one(organisation, id)}/confirm`, body({ key })), SOURCES));
}

export async function setCountedJobs(organisation: string, id: string, jobs: readonly string[]): Promise<MonitorSource> {
  return parseSource(jsonObject(await signedFetch('POST', `${one(organisation, id)}/jobs`, body({ jobs: [...jobs] })), SOURCES));
}

export interface JobCount {
  name: string;
  targets: number;
  down: number;
}

export interface JobList {
  jobs: JobCount[];
  incomplete: boolean;
  failure: Failure | null;
}

/** Asks a pinned Prometheus which jobs it has. Nothing is stored. */
export async function listJobs(organisation: string, id: string): Promise<JobList> {
  const r = jsonObject(await signedFetch('POST', `${one(organisation, id)}/job-list`, body({})), READING);
  const reading = r.reading != null && typeof r.reading === 'object' ? (r.reading as Record<string, unknown>) : {};
  const jobs = Array.isArray(reading.jobs)
    ? reading.jobs.flatMap((j): JobCount[] => {
        if (j == null || typeof j !== 'object') return [];
        const x = j as Record<string, unknown>;
        return typeof x.name === 'string' ? [{ name: x.name, targets: typeof x.targets === 'number' ? x.targets : 0, down: typeof x.down === 'number' ? x.down : 0 }] : [];
      })
    : [];
  return { jobs, incomplete: Array.isArray(r.incomplete) ? r.incomplete.length > 0 : r.incomplete === true, failure: parseFailure(r.failure) };
}

// ---- What is up and what is firing ----

export type Health = 'up' | 'down' | 'unknown';

export interface MonitorTarget {
  job: string;
  instance: string | null;
  /** The host of the address that was scraped or probed, or null. */
  host: string | null;
  health: Health;
  error: string | null;
  scrapedAt: number | null;
}

export interface MonitorAlert {
  name: string | null;
  severity: string | null;
  instance: string | null;
  hostname: string | null;
  device: string | null;
  /** When it began firing (ms), or null. */
  since: number | null;
  state: 'active' | 'suppressed' | 'unprocessed';
  /** Ids of the silences Alertmanager says hold this alert back. */
  silencedBy: string[];
}

export interface Matcher {
  name: string;
  value: string | null;
  regex: boolean;
  equal: boolean;
}

export interface MonitorSilence {
  id: string;
  state: 'active' | 'pending' | 'expired';
  startsAt: number | null;
  endsAt: number | null;
  by: string | null;
  matchers: Matcher[];
}

export interface MonitorRead {
  outcome: 'read';
  id: string;
  name: string;
  system: MonitorSystem;
  targets: MonitorTarget[];
  alerts: MonitorAlert[];
  silences: MonitorSilence[];
  /** A cut or partial read: its absence of a target is not "up", and nothing is called up from it. */
  incomplete: boolean;
}

export interface MonitorFailed {
  outcome: 'failed';
  id: string;
  name: string;
  system: MonitorSystem;
  failure: Failure;
}

export type MonitorSourceAnswer = MonitorRead | MonitorFailed;

export interface MonitorAnswer {
  sources: MonitorSourceAnswer[];
  /** Why nothing could be read (reading off, no reader, no Draw), or null. */
  unavailable: string | null;
  readAt: number;
  freshForMs: number;
}

const recs = (v: unknown): Record<string, unknown>[] => (Array.isArray(v) ? v.filter((x): x is Record<string, unknown> => x != null && typeof x === 'object' && !Array.isArray(x)) : []);
const s = (x: Record<string, unknown>, k: string): string | null => (typeof x[k] === 'string' && (x[k] as string) !== '' ? (x[k] as string) : null);
const ms = (x: Record<string, unknown>, k: string): number | null => {
  const t = s(x, k);
  if (t === null) return null;
  const n = Date.parse(t);
  return Number.isNaN(n) ? null : n;
};

function parseOne(r: Record<string, unknown>): MonitorSourceAnswer {
  const base = { id: s(r, 'id') ?? '', name: s(r, 'name') ?? 'the monitor', system: r.system === 'alertmanager' ? ('alertmanager' as const) : ('prometheus' as const) };
  const reading = r.reading != null && typeof r.reading === 'object' ? (r.reading as Record<string, unknown>) : null;
  if (r.outcome !== 'read' || reading === null) {
    return { outcome: 'failed', ...base, failure: parseFailure(r.failure) ?? { code: 'failed', message: 'The read failed.' } };
  }
  return {
    outcome: 'read',
    ...base,
    targets: recs(reading.targets).map((t) => ({
      job: s(t, 'job') ?? '',
      instance: s(t, 'instance'),
      host: s(t, 'host'),
      health: t.health === 'up' ? 'up' : t.health === 'down' ? 'down' : 'unknown',
      error: s(t, 'error'),
      scrapedAt: ms(t, 'scrapedAt'),
    })),
    alerts: recs(reading.alerts).map((a) => ({
      name: s(a, 'name'),
      severity: s(a, 'severity'),
      instance: s(a, 'instance'),
      hostname: s(a, 'hostname'),
      device: s(a, 'device'),
      since: ms(a, 'since'),
      state: a.state === 'active' ? 'active' : a.state === 'suppressed' ? 'suppressed' : 'unprocessed',
      silencedBy: Array.isArray(a.silencedBy) ? a.silencedBy.filter((i): i is string => typeof i === 'string') : [],
    })),
    silences: recs(reading.silences).map((x) => ({
      id: s(x, 'id') ?? '',
      state: x.state === 'active' ? 'active' : x.state === 'pending' ? 'pending' : 'expired',
      startsAt: ms(x, 'startsAt'),
      endsAt: ms(x, 'endsAt'),
      by: s(x, 'by'),
      matchers: recs(x.matchers).map((m) => ({ name: s(m, 'name') ?? '', value: s(m, 'value'), regex: m.regex === true, equal: m.equal !== false })),
    })),
    // Anything the reader cut, or any text it had to drop, makes the read partial: it never calls a device up.
    incomplete: (Array.isArray(r.incomplete) ? r.incomplete.length > 0 : r.incomplete === true) || (typeof r.drops === 'number' && r.drops > 0),
  };
}

export function parseMonitor(bytes: Uint8Array): MonitorAnswer {
  const r = jsonObject(bytes, READING);
  return {
    sources: recs(r.sources).map(parseOne),
    unavailable: typeof r.unavailable === 'string' ? r.unavailable : null,
    readAt: optInt(r, 'readAt', READING) ?? Date.now(),
    freshForMs: optInt(r, 'freshForMs', READING) ?? 120_000,
  };
}

export async function fetchMonitor(organisation: string, designId: string): Promise<MonitorAnswer> {
  return parseMonitor(await signedFetch('GET', `/organisations/${encodeURIComponent(organisation)}/designs/${encodeURIComponent(designId)}/monitor`));
}
