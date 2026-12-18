import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';

import type { VaultEntry } from '../../api/vault';
import { SourcesView, SweepView, sourceProblem, sweepRangeProblem, tokenLogins } from './DiscoverySections';

const noop = () => undefined;
const ranges = [{ cidr: '10.20.0.0/16', snmpPort: 161, sshPort: 22 }];

describe('Steward › Device reading: sources and the sweep', () => {
  it('offers only read-only API logins copied for Fathom as a token', () => {
    const e = (over: Partial<VaultEntry>) => ({ id: 'X', name: 'n', kind: 'api', readOnly: true, snmpAuth: null, fathom: { state: 'on' }, ...over }) as unknown as VaultEntry;
    expect(tokenLogins([e({ id: 'A', name: 'zabbix ro' }), e({ id: 'B', readOnly: false }), e({ id: 'C', kind: 'snmp' }), e({ id: 'D', fathom: null })])).toEqual([{ id: 'A', name: 'zabbix ro' }]);
  });

  it('keeps a source inside a listed range, on the API path, with a token', () => {
    const ok = { name: 'Z', address: '10.20.0.5', port: 443, path: '/zabbix/api_jsonrpc.php', tlsName: '', ca: '', login: 'L' };
    expect(sourceProblem(ok, ranges)).toBeNull();
    expect(sourceProblem({ ...ok, address: '192.0.2.5' }, ranges)).toBe('The address must be inside a management range above.');
    expect(sourceProblem({ ...ok, path: '/zabbix/' }, ranges)).toBe('The path ends in /api_jsonrpc.php.');
    expect(sourceProblem({ ...ok, login: '' }, ranges)).toBe('Choose the read-only API token.');
  });

  it('keeps a sweep inside a listed range', () => {
    expect(sweepRangeProblem('10.20.5.0/24', ranges)).toBeNull();
    expect(sweepRangeProblem('10.30.5.0/24', ranges)).toBe('A sweep stays inside a management range above.');
  });

  it('lists the sources and says the reader asks, not Fathom', () => {
    const html = renderToStaticMarkup(
      createElement(SourcesView, {
        sources: [{ id: 'S', system: 'zabbix', name: 'Zabbix, head office', address: '10.20.0.5', port: 443, path: '/zabbix/api_jsonrpc.php', tlsName: 'zbx.example.net', ca: null, login: 'L', addedBy: 'a', addedAt: 1_793_590_000_000 }],
        tokens: [{ id: 'L', name: 'zabbix ro' }],
        ranges,
        busy: false,
        error: null,
        onAdd: noop,
        onRemove: noop,
      }),
    );
    expect(html).toContain('Zabbix, head office');
    expect(html).toContain('https://zbx.example.net/zabbix/api_jsonrpc.php');
    expect(html).toContain('zabbix ro');
    expect(html).toContain('Fathom itself polls nothing');
    expect(html).toMatch(/Nov 2026/);
  });

  it('says what a sweep found and where the new ones wait', () => {
    const html = renderToStaticMarkup(createElement(SweepView, { ranges, busy: false, answer: { cidr: '10.20.5.0/24', asked: 254, answered: 3, fresh: 2 }, error: null, onSweep: noop }));
    expect(html).toContain('10.20.5.0/24: 3 of 254 addresses answered; 2 new, waiting for approval above.');
    expect(html).toContain('No port scan');
  });
});
