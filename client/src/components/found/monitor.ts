// What Prometheus and Alertmanager say about the drawn devices (ADR-0115). Pure: the open design, the answer the
// server read and the time in; a dot per drawn chassis out. Never stored in the design, never an alert Fathom sends.
//
// - A device is DOWN when every counted target Prometheus has for it is down, PARTLY DOWN when some are, UP when all
//   are up. A read the server cut (or that dropped text) calls nothing up. Prometheus says "down at the last read":
//   it keeps no "down since".
// - A device is matched by its management address (the host of the scraped or probed address), and then by its whole
//   hostname when that is the only device with it. Never by a short name, never by a guess.
// - Alertmanager says what is firing ("firing since", from its `startsAt`) and what is silenced.
// - "Expected" is Fathom's own: a plan under way, or planned with its window around now, that could touch the device.
//   A silence with no such plan is said so ("silenced in Alertmanager, no plan here"). Fathom never writes a silence.

import { MONITOR_WORDS, type MonitorAnswer, type MonitorAlert, type MonitorRead, type MonitorSilence, type MonitorTarget } from '../../api/monitor';
import { asString, edgesOut, fieldValue, parseNodeId, type Document } from '../../document/model';
import { isOver, listPlans } from '../../document/plans';
import { ago, staleAfter, type Dot } from './status';
import { workOnDevice } from '../reading/workOnDevice';

export interface Expected {
  planId: string;
  title: string;
  /** Under way now, or planned with its window around now. */
  why: 'running' | 'window';
}

const WINDOW = /^(\d{4})-(\d{2})-(\d{2})(?:[T ](\d{2}):(\d{2}))?/;

/** A window's two ends in ms, or null when it does not read. A date alone covers that whole day. */
export function windowMs(start: string, end: string): { from: number; to: number } | null {
  const at = (t: string, endOfDay: boolean): number | null => {
    const m = WINDOW.exec(t.trim());
    if (!m) return null;
    const d = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]), Number(m[4] ?? (endOfDay ? 23 : 0)), Number(m[5] ?? (endOfDay ? 59 : 0)), endOfDay && m[4] === undefined ? 59 : 0);
    const n = d.getTime();
    return Number.isNaN(n) ? null : n;
  };
  const from = at(start, false);
  const to = at(end === '' ? start : end, true);
  return from === null || to === null ? null : { from, to };
}

/** The plan that expects this device to be down now, or null: one under way that could touch it, else one not
 * started whose window is around `now`. Plans that are over expect nothing. */
export function expectedFor(doc: Document, deviceId: string, now: number): Expected | null {
  const work = workOnDevice(doc, deviceId);
  const running = work.running[0];
  if (running) return { planId: running.id, title: running.title, why: 'running' };
  for (const plan of work.planned) {
    const w = windowMs(plan.windowStart, plan.windowEnd);
    if (w !== null && w.from <= now && now <= w.to) return { planId: plan.id, title: plan.title, why: 'window' };
  }
  return null;
}

/** The devices a plan could touch that the monitor says are down now: the plan panel's "N of this plan's devices are down now". */
export function downInPlan(doc: Document, planId: string, dots: ReadonlyMap<string, Dot> | null): number {
  if (dots === null) return 0;
  const plan = listPlans(doc).find((p) => p.id === planId);
  if (!plan || isOver(plan)) return 0;
  let n = 0;
  const seen = new Set<string>();
  for (const dev of doc.nodes) {
    if (dev.absentSince !== undefined || parseNodeId(dev.id).kind !== 'Device' || seen.has(dev.id)) continue;
    if (!workOnDevice(doc, dev.id).running.concat(workOnDevice(doc, dev.id).planned).some((p) => p.id === planId)) continue;
    seen.add(dev.id);
    const chassis = edgesOut(doc, dev.id, 'HasChassis')[0]?.to;
    const dot = chassis ? dots.get(chassis) : undefined;
    if (dot && !dot.stale && dot.state === 'down') n += 1;
  }
  return n;
}

const lower = (v: string | null | undefined): string => (v ?? '').trim().toLowerCase();

/** The host part of an `instance` label: `10.0.0.5:9100` and `[fe80::1]:9100` and `sw1.lab:9100` give their host. */
export function hostOfInstance(instance: string | null): string | null {
  if (instance === null) return null;
  let t = instance.trim();
  t = t.replace(/^[a-z]+:\/\//i, '').replace(/[/?#].*$/, '');
  const v6 = /^\[([^\]]+)\](?::\d+)?$/.exec(t);
  if (v6) return v6[1]!.toLowerCase();
  if (/^[0-9a-f:]+$/i.test(t) && t.includes(':') && t.split(':').length > 2) return t.toLowerCase();
  return t.replace(/:\d+$/, '').toLowerCase() || null;
}

interface Drawn {
  id: string;
  chassis: string[];
  address: string | null;
  hostname: string | null;
}

function drawn(doc: Document): Drawn[] {
  const out: Drawn[] = [];
  for (const n of doc.nodes) {
    if (n.absentSince !== undefined || parseNodeId(n.id).kind !== 'Device') continue;
    const address = lower(asString(fieldValue(n.fields, 'Device.management_address')));
    const hostname = lower(asString(fieldValue(n.fields, 'Device.hostname')));
    out.push({ id: n.id, chassis: edgesOut(doc, n.id, 'HasChassis').map((e) => e.to), address: address || null, hostname: hostname || null });
  }
  return out;
}

/** The device a host (an address, or a whole hostname) names: the address first; a hostname only when one device has it. */
function deviceOf(devices: readonly Drawn[], host: string | null): Drawn | null {
  if (host === null || host === '') return null;
  const byAddress = devices.filter((d) => d.address === host);
  if (byAddress.length === 1) return byAddress[0]!;
  if (byAddress.length > 1) return null;
  const byName = devices.filter((d) => d.hostname === host);
  return byName.length === 1 ? byName[0]! : null;
}

function targetHost(t: MonitorTarget): string | null {
  return t.host !== null ? t.host.toLowerCase() : hostOfInstance(t.instance);
}

function alertHosts(a: MonitorAlert): (string | null)[] {
  return [hostOfInstance(a.instance), lower(a.hostname) || null, lower(a.device) || null];
}

/**
 * A device is silenced when Alertmanager itself says so: one of its alerts is held back by a silence
 * that is active in the same answer (`silencedBy`). Fathom evaluates no matcher: Alertmanager applies
 * a silence only when ALL its matchers match (prometheus.io/docs/alerting/latest/alertmanager/, read
 * 2026-12-26), and a regex or negated one is its own to judge.
 */
function silenced(firing: readonly MonitorAlert[], silences: readonly MonitorSilence[]): boolean {
  const active = new Set(silences.filter((s) => s.state === 'active').map((s) => s.id));
  return firing.some((a) => a.silencedBy.some((id) => active.has(id)));
}

interface Per {
  device: Drawn;
  from: string;
  down: number;
  up: number;
  total: number;
  error: string | null;
  lastScrape: number | null;
  firing: MonitorAlert[];
  silenced: boolean;
  complete: boolean;
}

/** Each drawn chassis whose device the monitors know, with the words to say about it. */
export function monitorDots(doc: Document, answer: MonitorAnswer | null, now: number): Map<string, Dot> {
  const out = new Map<string, Dot>();
  if (answer === null || answer.sources.length === 0) return out;
  const devices = drawn(doc);
  const stale = now - answer.readAt > staleAfter(answer.freshForMs);
  const per = new Map<string, Per>();
  const get = (d: Drawn, from: string): Per => {
    let p = per.get(d.id);
    if (!p) {
      p = { device: d, from, down: 0, up: 0, total: 0, error: null, lastScrape: null, firing: [], silenced: false, complete: true };
      per.set(d.id, p);
    }
    return p;
  };
  const silences = answer.sources.flatMap((s) => (s.outcome === 'read' ? s.silences : []));
  for (const src of answer.sources) {
    if (src.outcome !== 'read') continue;
    const from = `${MONITOR_WORDS[src.system]} (${src.name})`;
    readTargets(src, devices, from, get);
    for (const a of src.alerts) {
      const d = alertHosts(a).map((h) => deviceOf(devices, h)).find((x) => x !== null) ?? null;
      if (d) get(d, from).firing.push(a);
    }
  }
  for (const p of per.values()) p.silenced = silenced(p.firing, silences);
  for (const p of per.values()) {
    const expectedBy = expectedFor(doc, p.device.id, now);
    const notes: string[] = [];
    for (const a of p.firing.slice(0, 3)) {
      notes.push(`${a.name ?? 'An alert'} is ${a.state === 'suppressed' ? 'suppressed' : 'firing'}${a.since !== null ? ` since ${ago(now - a.since).replace(' ago', '')} ago` : ''}, in Alertmanager`);
    }
    if (p.firing.length > 3) notes.push(`and ${p.firing.length - 3} more alerts`);
    if (expectedBy) notes.push(`expected: the plan “${expectedBy.title || 'Untitled'}”, ${expectedBy.why === 'running' ? 'under way now' : 'its window is now'}`);
    else if (p.silenced) notes.push('silenced in Alertmanager, no plan here');
    const state = p.total > 0 && p.complete ? (p.down > 0 ? 'down' : p.up === p.total ? 'up' : 'unknown') : 'unknown';
    // An incomplete read can still show a device down (what it did read), but never up.
    const shown = p.total > 0 && !p.complete && p.down > 0 ? 'down' : state;
    if (p.total === 0 && notes.length === 0) continue;
    const dot: Dot = {
      state: shown,
      stale,
      readAt: answer.readAt,
      since: null,
      error: p.error,
      from: p.from,
      host: p.device.hostname ?? p.device.address ?? '',
      partly: shown === 'down' && p.down < p.total ? { down: p.down, of: p.total } : undefined,
      notes,
      expectedBy,
      atLastRead: p.total > 0,
    };
    for (const c of p.device.chassis) out.set(c, dot);
  }
  return out;
}

function readTargets(src: MonitorRead, devices: readonly Drawn[], from: string, get: (d: Drawn, from: string) => Per): void {
  for (const t of src.targets) {
    const d = deviceOf(devices, targetHost(t));
    if (!d) continue;
    const p = get(d, from);
    p.total += 1;
    if (t.health === 'down') {
      p.down += 1;
      p.error = p.error ?? t.error;
    } else if (t.health === 'up') p.up += 1;
    if (src.incomplete) p.complete = false;
  }
}

/** The expected-down words for a device the monitor says is down, for "It's down" and the plan panel. */
export function expectedWords(e: Expected | null): string {
  if (e === null) return '';
  return `The plan “${e.title || 'Untitled'}” ${e.why === 'running' ? 'is under way now' : 'has its window around now'} and could touch this device.`;
}


/** Why a monitor's status is missing for this person, in plain words, or null when some source was read. */
export function monitorProblem(answer: MonitorAnswer | null): string | null {
  if (answer === null || answer.sources.every((s) => s.outcome === 'read')) {
    return answer !== null && answer.sources.length === 0 && answer.unavailable !== null ? answer.unavailable : null;
  }
  const failed = answer.sources.filter((s) => s.outcome === 'failed');
  if (failed.length === 0) return null;
  const words = failed.map((s) => `${s.name}: ${s.failure.message}`);
  return answer.sources.some((s) => s.outcome === 'read') ? `Not all monitors were read (${words.join('; ')})` : words.join('; ');
}
