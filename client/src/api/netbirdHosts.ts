// NetBird hosts a Steward lets Fathom read (ADR-0114; `design_api/netbird_routes.rs` and `netbird_read.rs`).
//
// A host is a NetBird management API: NetBird Cloud by its public name (only after a Steward turns named public
// hosts on for the organisation), or a self-hosted one by an address inside a management range. The token stays in
// the vault. First contact ("Look") sends no token and shows the certificate and, for a chain to a shipped root, the
// issuing key; a Steward then types the last 16 hex characters of each key they were shown. Only then can a read
// send the token. A reading is checked here against the open design and nothing is applied until it is accepted.

import { toCanonicalBytes, type CanonValue } from '../document/canon';
import { arrayOf, asRec, bool, int, jsonObject, optStr, str } from './json';
import { signedFetch } from './signedFetch';

const HOSTS = 'NetBird hosts';
const READING = 'NetBird reading';

export type Trust = 'exact' | 'public_ca';

export interface ShownKey {
  key: string;
  name: string;
}

export interface Learned {
  certificate: string | null;
  issuers: ShownKey[];
}

export interface NetBirdHost {
  id: string;
  name: string;
  host: string;
  /** A self-hosted NetBird's address; `null` is a named public host. */
  address: string | null;
  trust: Trust;
  /** SHA-256 fingerprints: the one certificate for `exact`, up to four issuing keys for `public_ca`. */
  confirmed: string[];
  learned: Learned | null;
  routes: boolean;
  login: string;
  addedBy: string;
  addedAt: number;
}

export interface NewNetBirdHost {
  name: string;
  host: string;
  address: string;
  trust: Trust;
  routes: boolean;
  login: string;
}

function org(o: string): string {
  return `/organisations/${encodeURIComponent(o)}/netbird`;
}

function body(v: CanonValue): Uint8Array {
  return toCanonicalBytes(v);
}

function parseLearned(v: unknown): Learned | null {
  if (v == null || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, unknown>;
  const issuers = Array.isArray(r.issuers)
    ? r.issuers.flatMap((i): ShownKey[] => {
        if (i == null || typeof i !== 'object') return [];
        const k = (i as Record<string, unknown>).key;
        const n = (i as Record<string, unknown>).name;
        return typeof k === 'string' ? [{ key: k, name: typeof n === 'string' ? n : '' }] : [];
      })
    : [];
  return { certificate: typeof r.certificate === 'string' ? r.certificate : null, issuers };
}

export function parseHost(v: unknown): NetBirdHost {
  const r = asRec(v, HOSTS);
  const trust = str(r, 'trust', HOSTS);
  return {
    id: str(r, 'id', HOSTS),
    name: str(r, 'name', HOSTS),
    host: str(r, 'host', HOSTS),
    address: optStr(r, 'address', HOSTS),
    trust: trust === 'exact' ? 'exact' : 'public_ca',
    confirmed: arrayOf(r, 'confirmed', HOSTS).filter((c): c is string => typeof c === 'string'),
    learned: parseLearned(r.learned),
    routes: bool(r, 'routes', HOSTS),
    login: str(r, 'login', HOSTS),
    addedBy: str(r, 'addedBy', HOSTS),
    addedAt: int(r, 'addedAt', HOSTS),
  };
}

export interface NetBirdHosts {
  publicHosts: boolean;
  hosts: NetBirdHost[];
}

export function parseHosts(bytes: Uint8Array): NetBirdHosts {
  const r = jsonObject(bytes, HOSTS);
  return { publicHosts: bool(r, 'publicHosts', HOSTS), hosts: arrayOf(r, 'hosts', HOSTS).map(parseHost) };
}

export async function fetchNetBirdHosts(organisation: string): Promise<NetBirdHosts> {
  return parseHosts(await signedFetch('GET', org(organisation)));
}

export async function setPublicHosts(organisation: string, on: boolean): Promise<void> {
  await signedFetch('POST', `${org(organisation)}/public-hosts`, body({ on }));
}

/** The body a Steward sends. A public host leaves the address out, and what is the default is left out. */
export function hostBody(h: NewNetBirdHost): Uint8Array {
  const v: Record<string, CanonValue> = { name: h.name.trim(), host: h.host.trim().toLowerCase(), login: h.login };
  if (h.address.trim() !== '') v.address = h.address.trim();
  v.trust = h.trust;
  if (h.routes) v.routes = true;
  return body(v);
}

export async function addNetBirdHost(organisation: string, h: NewNetBirdHost): Promise<NetBirdHost> {
  return parseHost(jsonObject(await signedFetch('POST', `${org(organisation)}/hosts`, hostBody(h)), HOSTS));
}

export async function removeNetBirdHost(organisation: string, id: string): Promise<void> {
  await signedFetch('POST', `${org(organisation)}/hosts/${encodeURIComponent(id)}/remove`, body({}));
}

export async function setHostRoutes(organisation: string, id: string, on: boolean): Promise<void> {
  await signedFetch('POST', `${org(organisation)}/hosts/${encodeURIComponent(id)}/routes`, body({ on }));
}

/** What a first contact answered: the certificate and issuing keys shown, or why it failed. */
export interface LookAnswer {
  outcome: 'learned' | 'failed';
  learned: Learned | null;
  failure: { code: string; message: string } | null;
}

function parseFailure(v: unknown): { code: string; message: string } | null {
  if (v == null || typeof v !== 'object' || Array.isArray(v)) return null;
  const r = v as Record<string, unknown>;
  return { code: typeof r.code === 'string' ? r.code : 'failed', message: typeof r.message === 'string' ? r.message : 'The read failed.' };
}

export async function lookAtHost(organisation: string, id: string): Promise<LookAnswer> {
  const r = jsonObject(await signedFetch('POST', `${org(organisation)}/hosts/${encodeURIComponent(id)}/learn`, body({})), READING);
  return { outcome: r.outcome === 'learned' ? 'learned' : 'failed', learned: parseLearned(r), failure: parseFailure(r.failure) };
}

/** Confirms the keys whose last 16 hex characters are typed; the list replaces the old one. */
export async function confirmKeys(organisation: string, id: string, keys: readonly string[]): Promise<NetBirdHost> {
  return parseHost(jsonObject(await signedFetch('POST', `${org(organisation)}/hosts/${encodeURIComponent(id)}/confirm`, body({ keys: [...keys] })), HOSTS));
}

/** What a read answered: the reading as the reader wrote it (shape checked by the review), and what was left out. */
export interface ReadAnswer {
  outcome: 'read' | 'failed';
  reading: unknown;
  incomplete: string[];
  failed: Record<string, unknown>;
  drops: number;
  withheld: number;
  notModelled: Record<string, number>;
  failure: { code: string; message: string } | null;
}

export function parseRead(bytes: Uint8Array): ReadAnswer {
  const r = jsonObject(bytes, READING);
  const nm: Record<string, number> = {};
  if (r.notModelled != null && typeof r.notModelled === 'object' && !Array.isArray(r.notModelled)) {
    for (const [k, v] of Object.entries(r.notModelled as Record<string, unknown>)) if (typeof v === 'number') nm[k] = v;
  }
  return {
    outcome: r.outcome === 'read' ? 'read' : 'failed',
    reading: r.reading,
    incomplete: Array.isArray(r.incomplete) ? r.incomplete.filter((x): x is string => typeof x === 'string') : [],
    failed: r.failed != null && typeof r.failed === 'object' && !Array.isArray(r.failed) ? (r.failed as Record<string, unknown>) : {},
    drops: typeof r.drops === 'number' ? r.drops : 0,
    withheld: typeof r.withheld === 'number' ? r.withheld : 0,
    notModelled: nm,
    failure: parseFailure(r.failure),
  };
}

export async function readNetBirdHost(organisation: string, design: string, id: string): Promise<ReadAnswer> {
  return parseRead(
    await signedFetch('POST', `/organisations/${encodeURIComponent(organisation)}/designs/${encodeURIComponent(design)}/netbird/hosts/${encodeURIComponent(id)}/read`, body({})),
  );
}
