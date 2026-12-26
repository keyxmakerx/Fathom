import { describe, expect, it } from 'vitest';

import { parseMonitor } from '../../api/monitor';
import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { edgesOut, emptyDocument, parseNodeId, type Document } from '../../document/model';
import { TYPED_AS_WRITTEN, addStep, createPlan, startPlan } from '../../document/plans';
import { tick } from '../troubleshoot/fixtures';
import { downInPlan, expectedFor, hostOfInstance, monitorDots, monitorProblem, windowMs } from './monitor';
import { dotTag, dotWords } from './status';

const OPTS = { now: 1_700_000_000_000, actor: 'test' };
const NOW = new Date(2026, 11, 26, 2, 30).getTime();

function device(doc: Document, hostname: string, ip: string | null) {
  const had = new Set(doc.nodes.map((n) => n.id));
  let d = createSketchDevice(doc, { ...OPTS, hostname });
  const deviceId = d.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === 'Device')!.id;
  if (ip) d = setDeviceField(d, deviceId, 'management_address', ip, OPTS);
  return { doc: d, deviceId, chassisId: edgesOut(d, deviceId, 'HasChassis')[0]!.to };
}

const target = (job: string, host: string, health: string, extra: object = {}) => ({ job, instance: `${host}:9100`, host, health, error: null, scrapedAt: null, ...extra });

function answer(sources: object[], readAt = NOW - 60_000) {
  return parseMonitor(new TextEncoder().encode(JSON.stringify({ sources, readAt, freshForMs: 120_000 })));
}

const prom = (targets: object[], extra: object = {}) => ({ id: 'P', name: 'Lab', system: 'prometheus', outcome: 'read', reading: { targets }, incomplete: false, ...extra });
const alerts = (a: object[], silences: object[] = []) => ({ id: 'A', name: 'Alerts', system: 'alertmanager', outcome: 'read', reading: { alerts: a, silences }, incomplete: false });

describe('what Prometheus and Alertmanager say about drawn devices (ADR-0115)', () => {
  const a = device(emptyDocument(), 'core-sw1', '10.20.0.1');
  const b = device(a.doc, 'edge-fw', null);
  const c = device(b.doc, 'ups-1', '10.20.0.30');
  const dupA = device(c.doc, 'twin', null);
  const dupB = device(dupA.doc, 'twin', null);
  const doc = dupB.doc;

  it('is down when every counted target is down, partly down when some are, up when all are up', () => {
    const dots = monitorDots(
      doc,
      answer([
        prom([
          target('node', '10.20.0.1', 'up'),
          target('blackbox', '10.20.0.1', 'up'),
          target('node', '10.20.0.30', 'down', { error: 'connection refused' }),
          target('blackbox', '10.20.0.30', 'down'),
          target('node', 'edge-fw', 'down'),
          target('blackbox', 'edge-fw', 'up'),
        ]),
      ]),
      NOW,
    );
    expect(dots.get(a.chassisId)?.state).toBe('up');
    const ups = dots.get(c.chassisId)!;
    expect(ups).toMatchObject({ state: 'down', error: 'connection refused' });
    expect(ups.partly).toBeUndefined();
    expect(dotWords(ups, NOW)).toBe('down at the last read, 1 min ago, from Prometheus (Lab)');
    const fw = dots.get(b.chassisId)!;
    expect(fw).toMatchObject({ state: 'down', partly: { down: 1, of: 2 } });
    expect(dotWords(fw, NOW)).toContain('partly down (1 of 2 targets)');
    expect(dotTag(fw)).toBe('PARTLY DOWN');
  });

  it('matches by management address, then a whole hostname that only one device has, and never guesses', () => {
    const dots = monitorDots(doc, answer([prom([target('node', 'edge-fw', 'down'), target('node', 'twin', 'down'), target('node', 'edge', 'down'), target('node', '10.20.0.99', 'down')])]), NOW);
    expect(dots.get(b.chassisId)?.state).toBe('down');
    expect(dots.has(dupA.chassisId)).toBe(false);
    expect(dots.has(dupB.chassisId)).toBe(false);
    expect(dots.size).toBe(1);
  });

  it('never calls a device up from a cut read', () => {
    const cut = monitorDots(doc, answer([prom([target('node', '10.20.0.1', 'up'), target('node', '10.20.0.30', 'down')], { incomplete: true })]), NOW);
    expect(cut.get(a.chassisId)?.state).toBe('unknown');
    expect(cut.get(c.chassisId)?.state).toBe('down');
    const dropped = monitorDots(doc, answer([prom([target('node', '10.20.0.1', 'up')], { incomplete: false, drops: 2 })]), NOW);
    expect(dropped.get(a.chassisId)?.state).toBe('unknown');
  });

  it('greys a read that is too old and says nothing for a source that failed', () => {
    const old = monitorDots(doc, answer([prom([target('node', '10.20.0.1', 'up')])], NOW - 20 * 60_000), NOW);
    expect(old.get(a.chassisId)?.stale).toBe(true);
    expect(dotTag(old.get(a.chassisId)!)).toBeNull();
    const failed = monitorDots(doc, answer([{ id: 'P', name: 'Lab', system: 'prometheus', outcome: 'failed', failure: { code: 'login_refused', message: 'Prometheus refused the sign-in' } }]), NOW);
    expect(failed.size).toBe(0);
    expect(monitorDots(doc, null, NOW).size).toBe(0);
  });

  it('says what Alertmanager fires since when, and a silence with no plan here', () => {
    const since = new Date(NOW - 3 * 3_600_000).toISOString();
    const dots = monitorDots(
      doc,
      answer([
        prom([target('node', '10.20.0.30', 'down')]),
        alerts([{ name: 'HostDown', severity: 'page', instance: '10.20.0.30:9100', hostname: null, device: null, since, state: 'suppressed', silencedBy: ['S1'] }], [
          { id: 'S1', state: 'active', startsAt: null, endsAt: null, by: 'ann', matchers: [{ name: 'instance', value: '10.20.0.30:9100', regex: false, equal: true }] },
        ]),
      ]),
      NOW,
    );
    const ups = dots.get(c.chassisId)!;
    expect(ups.notes?.[0]).toBe('HostDown is suppressed since 3 h ago, in Alertmanager');
    expect(ups.notes).toContain('silenced in Alertmanager, no plan here');
    // A silence whose instance matcher matches but whose other matcher does not is not applied by
    // Alertmanager (all matchers must match): the alert is not held back, so the device is not silenced.
    const partial = monitorDots(
      doc,
      answer([
        prom([target('node', '10.20.0.30', 'down')]),
        alerts([{ name: 'HostDown', severity: 'page', instance: '10.20.0.30:9100', hostname: null, device: null, since, state: 'active', silencedBy: [] }], [
          { id: 'DISK', state: 'active', startsAt: null, endsAt: null, by: 'ann', matchers: [{ name: 'instance', value: '10.20.0.30:9100', regex: false, equal: true }, { name: 'alertname', value: 'DiskFull', regex: false, equal: true }] },
        ]),
      ]),
      NOW,
    );
    expect(partial.get(c.chassisId)!.notes).not.toContain('silenced in Alertmanager, no plan here');
    // An expired silence named by an alert does not count, and a silence with no alert of this device does nothing.
    const expired = monitorDots(
      doc,
      answer([
        prom([target('node', '10.20.0.30', 'down')]),
        alerts([{ name: 'HostDown', severity: null, instance: '10.20.0.30:9100', hostname: null, device: null, since, state: 'active', silencedBy: ['OLD'] }], [
          { id: 'OLD', state: 'expired', startsAt: null, endsAt: null, by: null, matchers: [] },
          { id: 'ELSE', state: 'active', startsAt: null, endsAt: null, by: null, matchers: [{ name: 'instance', value: '10.20.0.30.*', regex: true, equal: true }] },
        ]),
      ]),
      NOW,
    );
    expect(expired.get(c.chassisId)!.notes).not.toContain('silenced in Alertmanager, no plan here');
    expect(monitorDots(doc, answer([alerts([], [{ id: 'S', state: 'active', startsAt: null, endsAt: null, by: null, matchers: [] }])]), NOW).size).toBe(0);
  });
});

describe('why a monitor is not shown', () => {
  it('says plainly why: reading off, a login the person does not hold, or a failed read', () => {
    const none = parseMonitor(new TextEncoder().encode(JSON.stringify({ sources: [], unavailable: 'reading is off for this organisation', readAt: NOW, freshForMs: 120_000 })));
    expect(monitorProblem(none)).toBe('reading is off for this organisation');
    const failed = answer([{ id: 'P', name: 'Lab', system: 'prometheus', outcome: 'failed', failure: { code: 'not_allowed', message: 'you cannot open the login this system is read with' } }]);
    expect(monitorProblem(failed)).toBe('Lab: you cannot open the login this system is read with');
    expect(monitorProblem(answer([prom([target('node', '10.20.0.30', 'up')])]))).toBeNull();
    expect(monitorProblem(null)).toBeNull();
  });
});

describe('expected: from Fathom\'s own plans', () => {
  const gate = TYPED_AS_WRITTEN;
  const a = device(emptyDocument(), 'core-sw1', '10.20.0.1');
  const rename = (id: string) => ({ kind: 'other' as const, change: 'Rename', edit: { t: 'field' as const, id, key: 'Device.hostname', value: 'x' }, gate, ...tick() });
  function planned(window: [string, string] | null, start = false) {
    const p = createPlan(a.doc, { title: 'Core swap', gate, ...(window ? { windowStart: window[0], windowEnd: window[1] } : {}), ...tick() });
    let doc = addStep(p.doc, p.id, rename(a.deviceId)).doc;
    if (start) doc = startPlan(doc, p.id, tick());
    return { doc, id: p.id };
  }

  it('reads a window, a date alone covering its whole day', () => {
    expect(windowMs('2026-12-26T02:00', '2026-12-26T04:00')).toEqual({ from: new Date(2026, 11, 26, 2, 0).getTime(), to: new Date(2026, 11, 26, 4, 0, 0).getTime() });
    const day = windowMs('2026-12-26', '2026-12-26')!;
    expect(NOW >= day.from && NOW <= day.to).toBe(true);
    expect(windowMs('tonight', 'late')).toBeNull();
  });

  it('expects a plan under way, or one whose window is around now, and nothing else', () => {
    expect(expectedFor(planned(null, true).doc, a.deviceId, NOW)).toMatchObject({ title: 'Core swap', why: 'running' });
    expect(expectedFor(planned(['2026-12-26T02:00', '2026-12-26T04:00']).doc, a.deviceId, NOW)).toMatchObject({ why: 'window' });
    expect(expectedFor(planned(['2026-12-26T05:00', '2026-12-26T06:00']).doc, a.deviceId, NOW)).toBeNull();
    expect(expectedFor(planned(null).doc, a.deviceId, NOW)).toBeNull();
    expect(expectedFor(a.doc, a.deviceId, NOW)).toBeNull();
  });

  it('puts the plan on the dot, and counts a plan\'s down devices', () => {
    const p = planned(['2026-12-26T02:00', '2026-12-26T04:00']);
    const dots = monitorDots(p.doc, answer([prom([target('node', '10.20.0.1', 'down')])]), NOW);
    expect(dots.get(a.chassisId)?.expectedBy).toMatchObject({ title: 'Core swap', why: 'window' });
    expect(dots.get(a.chassisId)?.notes).toContain('expected: the plan “Core swap”, its window is now');
    expect(downInPlan(p.doc, p.id, dots)).toBe(1);
    expect(downInPlan(p.doc, p.id, null)).toBe(0);
  });
});

describe('an instance label', () => {
  it('gives its host', () => {
    expect(hostOfInstance('10.0.0.5:9100')).toBe('10.0.0.5');
    expect(hostOfInstance('Sw1.Lab:9100')).toBe('sw1.lab');
    expect(hostOfInstance('[fe80::1]:9100')).toBe('fe80::1');
    expect(hostOfInstance('https://10.0.0.5/metrics')).toBe('10.0.0.5');
    expect(hostOfInstance(null)).toBeNull();
  });
});
