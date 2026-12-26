import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { NetBirdHost } from '../../api/netbirdHosts';
import { NetBirdHostsView, candidates, hostProblem, keysProblem, splitFingerprint, tail16, typedTail } from './NetBirdHostsSection';

const noop = () => undefined;
const ranges = [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }];
const KEY_A = 'DF:86:89:2F:CA:1C:12:CD:50:BC:6A:0E:DA:B4:A2:95:2D:FC:39:01:51:9E:D0:6A:0B:38:C9:C0:3D:C7:ED:EE';
const KEY_B = 'AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99';

const host = (over: Partial<NetBirdHost> = {}): NetBirdHost => ({
  id: 'H1',
  name: 'NetBird Cloud',
  host: 'api.netbird.io',
  address: null,
  trust: 'public_ca',
  confirmed: [],
  learned: { certificate: KEY_B, issuers: [{ key: KEY_A, name: 'Test Issuer A' }] },
  routes: false,
  login: 'L',
  addedBy: 'a',
  addedAt: 1_793_590_000_000,
  ...over,
});

const view = (hosts: NetBirdHost[], over: Record<string, unknown> = {}) =>
  renderToStaticMarkup(
    createElement(NetBirdHostsView, {
      publicHosts: true,
      hosts,
      tokens: [{ id: 'L', name: 'netbird auditor' }],
      ranges,
      looked: {},
      lookFailed: {},
      busy: false,
      error: null,
      onPublic: noop,
      onAdd: noop,
      onRemove: noop,
      onLook: noop,
      onConfirm: noop,
      onRoutes: noop,
      ...over,
    }),
  );

describe('Steward › Device reading › NetBird', () => {
  it('says plainly that no token is sent until a key is confirmed, and shows what Fathom was shown to confirm', () => {
    const html = view([host()]);
    expect(html).toContain('No key confirmed: Fathom sends no token yet.');
    expect(html).toContain('Test Issuer A');
    // The part a Steward types is set apart, so it is the part they copy.
    expect(html).toContain('<b class="nbh__tail">3D:C7:ED:EE'.slice(0, 20));
    expect(html).toContain('Type the last 16 characters of each key you trust');
    expect(html).toContain('Key 4, last 16 characters');
    expect(html).not.toContain('Key 5, last 16 characters');
  });

  it('takes a pinned certificate as one certificate and says a confirmed host is read', () => {
    const html = view([host({ trust: 'exact', confirmed: [KEY_B], address: '10.20.0.9' })]);
    expect(html).toContain('Key 1, last 16 characters');
    expect(html).not.toContain('Key 2, last 16 characters');
    expect(html).toContain('One key confirmed');
    expect(html).toContain('Stop trusting');
  });

  it('matches what is typed against what was shown, and nothing else', () => {
    const h = host();
    const options = candidates(h, null);
    expect(options.map((o) => o.name)).toEqual(['Test Issuer A']);
    const tail = tail16(KEY_A);
    expect(tail).toBe('0b38c9c03dc7edee');
    expect(keysProblem([tail], h, options)).toBeNull();
    expect(keysProblem(['0B:38:C9:C0:3D:C7:ED:EE'], h, options)).toBeNull();
    expect(keysProblem(['0000000000000000'], h, options)).toContain('not the end of a key Fathom was shown');
    expect(keysProblem(['0b38c9c03dc7ede'], h, options)).toContain('last 16 characters');
    expect(keysProblem([tail, tail, tail, tail, tail], h, options)).toBe('A host holds at most four issuing keys.');
    expect(keysProblem([tail, tail], host({ trust: 'exact' }), options)).toBe('A pinned certificate is one certificate.');
    expect(typedTail(' 0B:38 c9c0 ')).toBe('0b38c9c0');
    expect(splitFingerprint(KEY_A).tail).toBe('0B:38:C9:C0:3D:C7:ED:EE');
  });

  it('keeps a public name behind the setting and a self-hosted address inside a listed range', () => {
    const ok = { name: 'NetBird', host: 'api.netbird.io', address: '', trust: 'public_ca' as const, routes: false, login: 'L' };
    expect(hostProblem(ok, ranges, true)).toBeNull();
    expect(hostProblem(ok, ranges, false)).toContain('Turn on named public hosts first');
    expect(hostProblem({ ...ok, address: '10.20.0.9', trust: 'exact' }, ranges, false)).toBeNull();
    expect(hostProblem({ ...ok, address: '192.0.2.5' }, ranges, true)).toBe('The address must be inside a management range above.');
    expect(hostProblem({ ...ok, host: '10.0.0.1' }, ranges, true)).toBe('The host is a DNS name, such as api.netbird.io.');
    expect(hostProblem({ ...ok, host: 'localhost' }, ranges, true)).toBe('The host is a DNS name, such as api.netbird.io.');
    expect(hostProblem({ ...ok, login: '' }, ranges, true)).toBe('Choose the read-only API token.');
  });
});
