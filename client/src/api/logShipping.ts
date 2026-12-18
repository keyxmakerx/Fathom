// Shipping the trail to a log server (sign-off d49): `design_api/log_ship_routes.rs`.
//
// `GET` and `POST /organisations/{o}/log-shipping`, `POST .../log-shipping/look` (reads the log
// server's certificate and sends nothing) and `POST .../log-shipping/test` (one test entry with the
// saved settings). Steward only. `hosts` is the operator's list; a host not on it is refused.
// And a folder's rule on who reads its designs' trail: `GET`/`POST .../scopes/{s}/trail-reading`.

import { arrayOf, jsonObject, optStr } from './json';
import { signedFetch } from './signedFetch';

const WHAT = 'log shipping';

export type ShipTransport = 'syslog_tls' | 'https_json';
/** How much of each entry leaves: `names` who, when, which design, the kind of change and the thing's name (the default);
 * `kinds` the same without the thing's name; `values` names plus the old and new values of plain layout fields. */
export type ShipLevel = 'kinds' | 'names' | 'values';

export const DEFAULT_PORT: Record<ShipTransport, number> = { syslog_tls: 6514, https_json: 443 };

export interface ShipSettings {
  on: boolean;
  transport: ShipTransport;
  host: string;
  port: number;
  path: string;
  level: ShipLevel;
  /** The accepted certificate's SHA-256 fingerprint, colon-separated hex, or null. */
  pin: string | null;
  /** HTTPS: the vault login whose password is the bearer token. */
  credential: string | null;
  setBy: string;
  setAt: number;
  lastSentAt: number | null;
  lastTryAt: number | null;
  lastError: string | null;
  dropped: number;
}

export interface LogShipping {
  hosts: string[];
  waiting: number;
  maxAgeDays: number;
  settings: ShipSettings | null;
}

function num(v: unknown): number | null {
  return typeof v === 'number' && Number.isFinite(v) ? v : null;
}

export function parseLogShipping(bytes: Uint8Array): LogShipping {
  const r = jsonObject(bytes, WHAT);
  const s = r.settings != null && typeof r.settings === 'object' ? (r.settings as Record<string, unknown>) : null;
  return {
    hosts: arrayOf(r, 'hosts', WHAT).filter((h): h is string => typeof h === 'string'),
    waiting: num(r.waiting) ?? 0,
    maxAgeDays: num(r.maxAgeDays) ?? 7,
    settings: s
      ? {
          on: s.on === true,
          transport: s.transport === 'https_json' ? 'https_json' : 'syslog_tls',
          host: typeof s.host === 'string' ? s.host : '',
          port: num(s.port) ?? 6514,
          path: typeof s.path === 'string' ? s.path : '',
          level: s.level === 'kinds' || s.level === 'values' ? s.level : 'names',
          pin: optStr(s, 'pin', WHAT),
          credential: optStr(s, 'credential', WHAT),
          setBy: typeof s.setBy === 'string' ? s.setBy : '',
          setAt: num(s.setAt) ?? 0,
          lastSentAt: num(s.lastSentAt),
          lastTryAt: num(s.lastTryAt),
          lastError: optStr(s, 'lastError', WHAT),
          dropped: num(s.dropped) ?? 0,
        }
      : null,
  };
}

const base = (organisation: string) => `/organisations/${encodeURIComponent(organisation)}/log-shipping`;

/** Canonical JSON (sorted keys, one newline), the shape every signed body takes. Null and undefined are left out. */
export function canonicalBody(value: Record<string, unknown>): Uint8Array {
  const keys = Object.keys(value)
    .filter((k) => value[k] !== undefined && value[k] !== null)
    .sort();
  return new TextEncoder().encode(`{${keys.map((k) => `${JSON.stringify(k)}:${JSON.stringify(value[k])}`).join(',')}}\n`);
}

export async function fetchLogShipping(organisation: string): Promise<LogShipping> {
  return parseLogShipping(await signedFetch('GET', base(organisation)));
}

export interface ShipRequest {
  on: boolean;
  transport: ShipTransport;
  host: string;
  port: number;
  path: string;
  level: ShipLevel;
  pin: string | null;
  credential: string | null;
}

/** The body a Steward sends. A default port, an empty path and an unused login are left out. */
export function shipBody(req: ShipRequest): Uint8Array {
  return canonicalBody({
    on: req.on,
    transport: req.transport,
    host: req.host.trim().toLowerCase(),
    port: req.port === DEFAULT_PORT[req.transport] ? undefined : req.port,
    path: req.transport === 'https_json' && req.path.trim() !== '' ? req.path.trim() : undefined,
    level: req.level,
    pin: req.pin,
    credential: req.transport === 'https_json' ? req.credential : undefined,
  });
}

/** Saves the settings. `dropped` counts entries that waited for the old host, or for a log server now turned off, and were
 * not sent. */
export async function saveLogShipping(organisation: string, req: ShipRequest): Promise<{ changed: boolean; dropped: number }> {
  const bytes = await signedFetch('POST', base(organisation), shipBody(req));
  const r = JSON.parse(new TextDecoder().decode(bytes)) as { changed?: unknown; dropped?: unknown };
  return { changed: r.changed === true, dropped: typeof r.dropped === 'number' && r.dropped > 0 ? r.dropped : 0 };
}

/** What a save says about entries it did not send. */
export function droppedWords(n: number, on: boolean): string {
  const what = n === 1 ? '1 waiting entry was' : `${n} waiting entries were`;
  return on ? `${what} not sent: they were meant for the previous host.` : `${what} not sent, because shipping is now off.`;
}

/** Reads the certificate the log server presents. Nothing is sent to it. */
export async function lookAtCertificate(
  organisation: string,
  host: string,
  port: number,
  transport: ShipTransport,
): Promise<{ fingerprint: string } | { error: string }> {
  const bytes = await signedFetch(
    'POST',
    `${base(organisation)}/look`,
    canonicalBody({ host: host.trim().toLowerCase(), port, transport }),
  );
  const r = jsonObject(bytes, WHAT);
  if (typeof r.fingerprint === 'string') return { fingerprint: r.fingerprint };
  return { error: typeof r.error === 'string' ? r.error : 'The log server did not answer.' };
}

export async function sendTest(organisation: string): Promise<{ ok: boolean; error: string | null }> {
  const r = jsonObject(await signedFetch('POST', `${base(organisation)}/test`, canonicalBody({})), WHAT);
  return { ok: r.ok === true, error: typeof r.error === 'string' ? r.error : null };
}

/** A fingerprint shortened the way the page shows it: the first and last two pairs. */
export function shortFingerprint(fp: string): string {
  const parts = fp.split(':');
  return parts.length > 4 ? `${parts.slice(0, 2).join(':')}:…:${parts.slice(-2).join(':')}` : fp;
}

// ---- A folder's rule on who reads its designs' trail ----

export interface TrailReading {
  drawAndUp: boolean;
  /** A folder above already hides it, so this folder's own switch changes nothing. */
  fromAbove: boolean;
}

const trailPath = (organisation: string, scope: string) =>
  `/organisations/${encodeURIComponent(organisation)}/scopes/${encodeURIComponent(scope)}/trail-reading`;

export async function fetchTrailReading(organisation: string, scope: string): Promise<TrailReading> {
  const r = jsonObject(await signedFetch('GET', trailPath(organisation, scope)), 'trail reading');
  return { drawAndUp: r.drawAndUp === true, fromAbove: r.fromAbove === true };
}

export async function saveTrailReading(organisation: string, scope: string, drawAndUp: boolean): Promise<boolean> {
  const bytes = await signedFetch('POST', trailPath(organisation, scope), canonicalBody({ drawAndUp }));
  return (JSON.parse(new TextDecoder().decode(bytes)) as { changed?: unknown }).changed === true;
}

/** Every folder whose own rule keeps its designs' trail to people who can draw. */
export async function fetchTrailRules(organisation: string): Promise<ReadonlySet<string>> {
  const r = jsonObject(await signedFetch('GET', `/organisations/${encodeURIComponent(organisation)}/trail-reading`), 'trail reading');
  return new Set(arrayOf(r, 'scopes', 'trail reading').filter((x): x is string => typeof x === 'string'));
}

