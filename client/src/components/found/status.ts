// Up or down, as the monitor says (sign-off research-discovery-status, Status A; #58). Pure: the
// status the server read from the design's source, the open design and the time in; one dot per
// drawn chassis out. Never stored in the design, never an alert, and never "up" from an old read:
// a dot older than its refresh greys out and says how old it is.
//
// A Zabbix host interface's `available` is 0 unknown, 1 available, 2 unavailable, and `errors_from`
// is when it became unavailable (Zabbix 7.0 source, `create/src/schema.tmpl` and
// `include/defines.inc.php`, read 2026-12-11). A host with any interface unavailable is down; one
// with an interface available and none unavailable is up; anything else says nothing.

import type { StatusAnswer, StatusHost } from '../../api/discovery';
import { SYSTEM_WORDS } from '../../api/discovery';
import { asString, edgesOut, fieldValue, parseNodeId, type Document } from '../../document/model';
import { sameName } from '../reading/differences';

/** How often an open design asks again. The server answers from memory for two minutes. */
export const POLL_MS = 3 * 60_000;

export type DotState = 'up' | 'down' | 'unknown';

export interface Dot {
  state: DotState;
  /** Older than a refresh and a held answer together: shown grey, and never as up. */
  stale: boolean;
  readAt: number;
  /** When an interface became unavailable (ms), for a down host. */
  since: number | null;
  error: string | null;
  /** "Zabbix", or the source's own name when it has one. */
  from: string;
  host: string;
  /** From a Prometheus read (ADR-0115): some, not all, of a device's counted targets are down. */
  partly?: { down: number; of: number };
  /** Said under the dot: what Alertmanager fires or silences, and whether Fathom's own plans expect it. */
  notes?: string[];
  /** Fathom's own plan that expects this device to be down now, from the design (never from the monitor). */
  expectedBy?: { planId: string; title: string; why: 'running' | 'window' } | null;
  /** The monitor is Prometheus: it says "at the last read", never "since". */
  atLastRead?: boolean;
}

export function staleAfter(freshForMs: number): number {
  return POLL_MS + freshForMs + 60_000;
}

function stateOf(h: StatusHost): { state: DotState; since: number | null; error: string | null } {
  if (!h.monitored) return { state: 'unknown', since: null, error: null };
  const down = h.interfaces.filter((i) => i.available === 2);
  if (down.length > 0) {
    const since = down.map((i) => i.since).filter((s): s is number => s !== null);
    return { state: 'down', since: since.length > 0 ? Math.min(...since) * 1000 : null, error: down.find((i) => i.error !== null)?.error ?? null };
  }
  if (h.interfaces.some((i) => i.available === 1)) return { state: 'up', since: null, error: null };
  return { state: 'unknown', since: null, error: null };
}

/** Each drawn chassis whose device the monitor knows, by management address first and then by name. */
export function dotsByChassis(doc: Document, answer: StatusAnswer | null, now: number): Map<string, Dot> {
  const out = new Map<string, Dot>();
  if (answer === null || answer.outcome !== 'read' || answer.hosts.length === 0) return out;
  const byIp = new Map<string, StatusHost>();
  for (const h of answer.hosts) for (const i of h.interfaces) if (i.ip !== null && !byIp.has(i.ip)) byIp.set(i.ip, h);
  const stale = now - answer.readAt > staleAfter(answer.freshForMs);
  const from = (SYSTEM_WORDS as Readonly<Record<string, string | undefined>>)[answer.system] ?? 'the monitor';
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    const ip = asString(fieldValue(n.fields, 'Device.management_address'));
    const name = asString(fieldValue(n.fields, 'Device.hostname'));
    const host =
      (ip ? byIp.get(ip) : undefined) ??
      (name ? answer.hosts.find((h) => [h.host, h.name].some((x) => x !== null && sameName(x, name))) : undefined);
    if (!host) continue;
    const s = stateOf(host);
    const dot: Dot = { ...s, stale, readAt: answer.readAt, from, host: host.name ?? host.host ?? host.hostid };
    for (const e of edgesOut(doc, n.id, 'HasChassis')) out.set(e.to, dot);
  }
  return out;
}

export function ago(ms: number): string {
  const min = Math.max(0, Math.round(ms / 60_000));
  if (min < 1) return 'just now';
  if (min < 60) return `${min} min ago`;
  const h = Math.round(min / 60);
  return h < 48 ? `${h} h ago` : `${Math.round(h / 24)} days ago`;
}

/** The dot in words: "down, 4 min ago, from Zabbix". A stale dot says only how old it is. */
export function dotWords(dot: Dot, now: number): string {
  const age = ago(now - dot.readAt);
  if (dot.stale) return `no recent status; last read ${age}, from ${dot.from}`;
  if (dot.state === 'unknown') return `${dot.from} does not know, read ${age}`;
  if (dot.partly) return `partly down (${dot.partly.down} of ${dot.partly.of} targets), ${age}, from ${dot.from}`;
  if (dot.atLastRead && dot.state === 'down') return `down at the last read, ${age}, from ${dot.from}`;
  return `${dot.state}, ${age}, from ${dot.from}`;
}

/** The short word on the canvas. Up says nothing, so a healthy design stays quiet. */
export function dotTag(dot: Dot): string | null {
  if (dot.stale) return null;
  if (dot.state !== 'down') return null;
  return dot.partly ? 'PARTLY DOWN' : 'DOWN';
}
