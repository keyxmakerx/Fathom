import { describe, expect, it } from 'vitest';

import { parseFound, parseSources, sourceBody, sweepProblem } from './discovery';

const dec = (b: Uint8Array) => new TextDecoder().decode(b);

describe('monitoring sources and the sweep (#56, #58)', () => {
  it('sends a source as canonical JSON, leaving out the defaults and empty fields', () => {
    const body = sourceBody({ name: ' Zabbix ', address: '10.20.0.5', port: 443, path: '/zabbix/api_jsonrpc.php', tlsName: '', ca: '', login: 'L' });
    expect(dec(body)).toBe('{"address":"10.20.0.5","login":"L","name":"Zabbix","system":"zabbix"}\n');
    const full = sourceBody({ name: 'Z', address: '10.20.0.5', port: 8443, path: '/api_jsonrpc.php', tlsName: 'zbx.example.net', ca: 'PEM', login: 'L' });
    expect(dec(full)).toBe('{"address":"10.20.0.5","ca":"PEM","login":"L","name":"Z","path":"/api_jsonrpc.php","port":8443,"system":"zabbix","tlsName":"zbx.example.net"}\n');
  });

  it('refuses a sweep wider than a /24 before it is sent', () => {
    expect(sweepProblem('10.20.5.0/24')).toBeNull();
    expect(sweepProblem('10.20.5.0/28')).toBeNull();
    expect(sweepProblem('10.20.0.0/16')).toBe('A sweep is at most a /24.');
    expect(sweepProblem('10.20.5.0')).toBe('Add a prefix length, such as /24.');
    expect(sweepProblem('fd00::/112')).toBe('A sweep is at most a /120.');
  });

  it('reads the Found list’s store, keeping only known decisions', () => {
    const f = parseFound(
      new TextEncoder().encode(
        JSON.stringify({
          readings: [{ element: 'D1', device: { lldp: {} }, readAt: 5 }],
          hosts: { reading: { hosts: [{ hostid: '1' }], version: '7.0.5' }, readAt: 6, source: 'S' },
          agents: [{ address: '10.0.0.1', engineId: 'ab', state: 'seen', seenAt: 7 }],
          sources: [{ id: 'S', name: 'Zabbix', system: 'zabbix' }],
          choices: { source: 'S', groups: ['Servers'], decisions: { 'ip:10.0.0.1': 'hidden', 'ip:10.0.0.2': 'eaten' } },
        }),
      ),
    );
    expect(f.readings[0]).toEqual({ element: 'D1', device: { lldp: {} }, macarp: null, readAt: 5 });
    expect(f.hosts).toEqual({ source: 'S', readAt: 6, hosts: [{ hostid: '1' }] });
    expect(f.choices.decisions).toEqual({ 'ip:10.0.0.1': 'hidden' });
    expect(parseFound(new TextEncoder().encode('{"readings":[],"hosts":null,"agents":[],"sources":[],"choices":{}}')).hosts).toBeNull();
  });
});

describe('a source that cannot be trusted', () => {
  it('comes back with its id and name only, marked, to be removed', () => {
    const list = parseSources(new TextEncoder().encode('{"sources":[{"id":"S1","name":"By hand","untrusted":true}]}'));
    expect(list).toEqual([{ id: 'S1', system: 'zabbix', name: 'By hand', address: '', port: 0, path: '', tlsName: null, ca: null, login: '', addedBy: '', addedAt: 0, untrusted: true }]);
  });
});

