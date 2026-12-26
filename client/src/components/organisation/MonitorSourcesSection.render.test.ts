import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { MonitorSource } from '../../api/monitor';
import { sourceBody } from '../../api/monitor';
import type { VaultEntry } from '../../api/vault';
import { MonitorSourcesView, monitorLogins, monitorProblem, pinProblem, toggleJob } from './MonitorSourcesSection';

const noop = () => undefined;
const ranges = [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }];
const CERT = 'AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99';

const source = (over: Partial<MonitorSource> = {}): MonitorSource => ({
  id: 'S1',
  system: 'prometheus',
  name: 'Prometheus in the lab',
  address: '10.20.0.9',
  port: 9090,
  tlsName: null,
  auth: 'none',
  login: null,
  confirmed: '',
  learned: CERT,
  jobs: [],
  addedBy: 'a',
  addedAt: 1_793_590_000_000,
  ...over,
});

const view = (sources: MonitorSource[], over: Record<string, unknown> = {}) =>
  renderToStaticMarkup(
    createElement(MonitorSourcesView, {
      sources,
      logins: () => [],
      ranges,
      looked: {},
      lookFailed: {},
      found: {},
      foundFailed: {},
      busy: false,
      error: null,
      onAdd: noop,
      onRemove: noop,
      onLook: noop,
      onPin: noop,
      onFindJobs: noop,
      onSaveJobs: noop,
      ...over,
    }),
  );

describe('Steward › Device reading › Monitoring (ADR-0115)', () => {
  it('says a login is sent nowhere until a certificate is pinned, and shows the certificate to type the end of', () => {
    const html = view([source()]);
    expect(html).toContain('No certificate pinned: Fathom sends no login yet.');
    expect(html).toContain('The certificate Fathom was shown');
    expect(html).toContain('<b class="nbh__tail">22:33:44:55:66:77:88:99</b>');
    const pinned = view([source({ confirmed: CERT })]);
    expect(pinned).toContain('Certificate pinned');
    expect(pinned).not.toContain('No certificate pinned');
  });

  it('offers jobs only for a Prometheus, and says nothing is shown while none counts', () => {
    expect(view([source()])).toContain('With none ticked Fathom shows nothing for this Prometheus.');
    const am = view([source({ system: 'alertmanager', name: 'Alerts' })]);
    expect(am).not.toContain('Jobs that count as reachability');
    const listed = view([source({ confirmed: CERT, jobs: ['blackbox'] })], { found: { S1: { jobs: [{ name: 'node', targets: 12, down: 1 }, { name: 'blackbox', targets: 5, down: 0 }], incomplete: false } } });
    expect(listed).toContain('12 targets, 1 down now');
    expect(listed).toContain('Count this job');
  });

  it('keeps the words about what Prometheus and the proxy really take', () => {
    const html = view([], {});
    expect(html).toContain('No Prometheus or Alertmanager is listed.');
    expect(html).toContain('never writes to either system');
  });
});

describe('what a Steward types', () => {
  const ok = { system: 'prometheus' as const, name: 'Lab', address: '10.20.0.9', port: '', tlsName: '', auth: 'none' as const, login: '' };
  it('is checked before it is sent', () => {
    expect(monitorProblem(ok, ranges)).toBeNull();
    expect(monitorProblem({ ...ok, address: 'prom.lab' }, ranges)).toMatch(/IP address/);
    expect(monitorProblem({ ...ok, address: '192.168.1.1' }, ranges)).toMatch(/inside a management range/);
    expect(monitorProblem({ ...ok, port: '0' }, ranges)).toMatch(/port/);
    expect(monitorProblem({ ...ok, tlsName: '10.0.0.1' }, ranges)).toMatch(/DNS name/);
    expect(monitorProblem({ ...ok, auth: 'basic' }, ranges)).toMatch(/login/);
    expect(monitorProblem({ ...ok, auth: 'bearer', login: 'cred_X' }, ranges)).toBeNull();
  });

  it('sends no login with no sign-in, and the port only when given', () => {
    const body = (s: Parameters<typeof sourceBody>[0]) => JSON.parse(new TextDecoder().decode(sourceBody(s))) as Record<string, unknown>;
    expect(body(ok)).toEqual({ address: '10.20.0.9', name: 'Lab', system: 'prometheus' });
    expect(body({ ...ok, port: '9443', auth: 'basic', login: 'cred_X', tlsName: 'Prom.Lab' })).toEqual({ address: '10.20.0.9', auth: 'basic', login: 'cred_X', name: 'Lab', port: 9443, system: 'prometheus', tlsName: 'prom.lab' });
  });

  it('pins only the end of a certificate Fathom showed', () => {
    expect(pinProblem('', source())).toBeNull();
    expect(pinProblem('22:33:44:55:66:77:88:99', source())).toBeNull();
    expect(pinProblem('0000000000000000', source())).toMatch(/not the end/);
    expect(pinProblem('2233', source())).toMatch(/16 characters/);
  });

  it('counts at most twenty jobs, each once', () => {
    let chosen: string[] = [];
    for (let i = 0; i < 25; i++) chosen = toggleJob(chosen, `j${i}`);
    expect(chosen).toHaveLength(20);
    expect(toggleJob(['a', 'b'], 'a')).toEqual(['b']);
  });

  it('offers only read-only logins Fathom may copy, of the kind the sign-in needs', () => {
    const e = (kind: string, readOnly: boolean, state: string): VaultEntry => ({ id: kind + state, name: kind, kind, readOnly, fathom: { state } }) as unknown as VaultEntry;
    const all = [e('api', true, 'on'), e('api', false, 'on'), e('login', true, 'on'), e('login', true, 'off')];
    expect(monitorLogins(all, 'bearer').map((x) => x.id)).toEqual(['apion']);
    expect(monitorLogins(all, 'basic').map((x) => x.id)).toEqual(['loginon']);
    expect(monitorLogins(all, 'none')).toEqual([]);
  });
});
