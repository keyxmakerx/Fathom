import { describe, expect, it } from 'vitest';

import type { Found } from '../../api/discovery';
import { addSketchPort, createSketchDevice } from '../../document/commands';
import { setDeviceField, setPortMac } from '../../document/edit';
import { asString, edgesIn, edgesOut, emptyDocument, fieldValue, parseNodeId, readPhysicalPortFields, type Document } from '../../document/model';
import { undo } from '../../document/undo';
import { addFinds, deviceName, finds, foundOrigin, tablesOf } from './found';

const OPTS = { now: 1_700_000_000_000, actor: 'test' };

function box(doc: Document, hostname: string, labels: string[]): { doc: Document; deviceId: string; chassisId: string; ports: string[] } {
  const had = new Set(doc.nodes.map((n) => n.id));
  let d = createSketchDevice(doc, { ...OPTS, hostname });
  const fresh = d.nodes.filter((n) => !had.has(n.id));
  const chassisId = fresh.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  const deviceId = fresh.find((n) => parseNodeId(n.id).kind === 'Device')!.id;
  const ports: string[] = [];
  for (const label of labels) {
    const before = new Set(d.nodes.map((n) => n.id));
    d = addSketchPort(d, chassisId, { label, connector: 'rj45', face: 'front' }, OPTS);
    ports.push(d.nodes.find((n) => !before.has(n.id) && parseNodeId(n.id).kind === 'PhysicalPort')!.id);
  }
  return { doc: d, deviceId, chassisId, ports };
}

/** A switch, core-sw1, with three ports drawn, and a server already drawn at 10.20.20.10 with a known MAC. */
function design() {
  const sw = box(emptyDocument(), 'core-sw1', ['Gi1/0/5', 'Gi1/0/7', 'Gi1/0/9']);
  const srv = box(sw.doc, 'db-01', ['eth0']);
  let doc = setDeviceField(srv.doc, srv.deviceId, 'management_address', '10.20.20.10', OPTS);
  doc = setPortMac(doc, srv.ports[0]!, '3c:22:fb:00:00:10', OPTS);
  return { doc, sw, srv };
}

const macarp = {
  interfaces: [
    { index: 5, name: 'Gi1/0/5' },
    { index: 7, name: 'Gi1/0/7' },
    { index: 9, name: 'Gi1/0/9' },
  ],
  mac: [
    { mac: '3c:22:fb:7e:02:9c', fdbId: 20, ifIndex: 5, status: 'learned' },
    { mac: '3c:22:fb:00:00:10', fdbId: 20, ifIndex: 7, status: 'learned' },
    { mac: '00:00:5e:00:01:01', fdbId: 1, ifIndex: null, status: 'self' },
  ],
  arp: [{ ip: '10.20.20.41', mac: '3c:22:fb:7e:02:9c', type: 'dynamic' }],
};

function found(sw: string, over: Partial<Found> = {}): Found {
  return {
    readings: [
      {
        element: sw,
        readAt: 1,
        macarp,
        device: {
          lldp: {
            local: [{ portNum: 9, portId: 'Gi1/0/9' }],
            remote: [
              { localPortNum: 9, sysName: 'ap-lobby.example.net', chassisId: 'aa:bb:cc:00:00:01', portId: 'eth0' },
              { localPortNum: 7, sysName: 'db-01.example.net', chassisId: '3c:22:fb:00:00:10', portId: 'eth0' },
            ],
          },
        },
      },
    ],
    hosts: {
      source: 'SRC',
      readAt: 2,
      hosts: [
        { hostid: '1', host: 'web-01', name: 'Web 01', monitored: true, interfaces: [{ ip: '10.20.20.41', main: 1 }], groups: ['Servers'], inventory: { vendor: 'Dell', model: 'R650', os: 'Ubuntu 24.04' } },
        { hostid: '2', host: 'db-01', name: 'DB', monitored: true, interfaces: [{ ip: '10.20.20.10', main: 1 }], groups: [], inventory: {} },
        { hostid: '3', host: 'printer 2', name: 'Printer', monitored: false, interfaces: [{ ip: '10.20.30.7', main: 1 }], groups: [], inventory: {} },
      ],
    },
    agents: [
      { address: '10.20.20.10', engineId: '80001f8880aa', state: 'approved', seenAt: 3 },
      { address: '10.20.40.2', engineId: '80001f8880bb', state: 'seen', seenAt: 3 },
    ],
    sources: [{ id: 'SRC', name: 'Zabbix', system: 'zabbix' }],
    choices: { source: 'SRC', groups: [], decisions: {} },
    ...over,
  };
}

describe('the Found list (#56)', () => {
  it('lists only what the design does not have, from all four places, merged by address and MAC', () => {
    const { doc, sw } = design();
    const list = finds(doc, found(sw.deviceId));
    const names = list.map((f) => f.name);
    // db-01 is drawn: not by LLDP, not by Zabbix, not by the sweep. The switch's own MAC (self) is never a find.
    expect(names).not.toContain('db-01');
    expect(names.sort()).toEqual(['ap-lobby', 'host-10-20-40-2', 'printer2', 'web-01']);
    // The MAC table's port Gi1/0/5 and Zabbix's web-01 share 10.20.20.41: one find, the monitor's name, and its cable.
    const web = list.find((f) => f.name === 'web-01')!;
    expect(web.from.sort()).toEqual(['mac', 'zabbix']);
    expect(web.key).toBe('ip:10.20.20.41');
    expect(web.mac).toBe('3c:22:fb:7e:02:9c');
    expect(web.port?.switchId).toBe(sw.deviceId);
    expect(web.what).toBe('Dell R650 · Ubuntu 24.04');
    expect(web.seen.join(' ')).toContain('core-sw1 Gi1/0/5');
    // Most places first.
    expect(list[0]!.name).toBe('web-01');
    const swept = list.find((f) => f.ip === '10.20.40.2')!;
    expect(swept.waiting).toBe(true);
    expect(list.find((f) => f.name === 'printer2')!.seen[0]).toContain('not monitored');
  });

  it('leaves out a source the design no longer reads', () => {
    const { doc, sw } = design();
    const list = finds(doc, found(sw.deviceId, { choices: { source: null, groups: [], decisions: {} } }));
    expect(list.map((f) => f.name)).not.toContain('printer2');
    expect(list.find((f) => f.ip === '10.20.20.41')!.from).toEqual(['mac']);
  });

  it('keeps a decision under any of the find’s keys, so one that gains an address keeps it', () => {
    const { doc, sw } = design();
    const decisions = { 'mac:3c:22:fb:7e:02:9c': 'ignored' as const, 'name:ap-lobby': 'hidden' as const };
    const list = finds(doc, found(sw.deviceId, { choices: { source: 'SRC', groups: [], decisions } }));
    expect(list.find((f) => f.name === 'web-01')!.decision).toBe('ignored');
    expect(list.find((f) => f.name === 'ap-lobby')!.decision).toBe('hidden');
  });

  it('never copies a withheld string or a hex value as a name', () => {
    const { doc, sw } = design();
    const f = found(sw.deviceId, {
      readings: [],
      agents: [],
      hosts: { source: 'SRC', readAt: 2, hosts: [{ hostid: '9', host: '[withheld: looked like a credential]', name: 'hex:00ff', interfaces: [{ ip: '10.20.50.5', main: 1 }] }] },
    });
    expect(finds(doc, f).map((x) => x.name)).toEqual(['host-10-20-50-5']);
    expect(deviceName('a b\tc', 'x')).toBe('abc');
    expect(deviceName('', 'x')).toBe('x');
  });

  it('reads a kept MAC-and-ARP reading as the MAC-table card’s rows', () => {
    const { table, arp } = tablesOf(macarp);
    expect(table.rows).toEqual([
      { port: 'Gi1/0/5', mac: '3c:22:fb:7e:02:9c', vlan: '20' },
      { port: 'Gi1/0/7', mac: '3c:22:fb:00:00:10', vlan: '20' },
    ]);
    expect(arp).toEqual([{ ip: '10.20.20.41', mac: '3c:22:fb:7e:02:9c' }]);
  });

  it('adds the ticked finds as one undo step: name, address, MAC and the cable to the switch port', () => {
    const { doc, sw } = design();
    const f = found(sw.deviceId);
    const keys = new Set(['ip:10.20.20.41', 'ip:10.20.40.2']);
    const next = addFinds(doc, f, keys, foundOrigin(doc), OPTS);
    expect(next.batches.length).toBe(doc.batches.length + 1);
    const devices = next.nodes.filter((n) => parseNodeId(n.id).kind === 'Device' && !doc.nodes.some((o) => o.id === n.id));
    const byName = new Map(devices.map((n) => [asString(fieldValue(n.fields, 'Device.hostname')), n]));
    expect([...byName.keys()].sort()).toEqual(['host-10-20-40-2', 'web-01']);
    const web = byName.get('web-01')!;
    expect(asString(fieldValue(web.fields, 'Device.management_address'))).toBe('10.20.20.41');
    const chassis = edgesOut(next, web.id, 'HasChassis')[0]!.to;
    const port = edgesOut(next, chassis, 'HasPort')[0]!.to;
    expect(readPhysicalPortFields(next.nodes.find((n) => n.id === port)!).mac).toBe('3c:22:fb:7e:02:9c');
    // Cabled to core-sw1 Gi1/0/5.
    const cable = edgesIn(next, port, 'Terminates')[0]!.from;
    expect(edgesOut(next, cable, 'Terminates').map((e) => e.to)).toContain(sw.ports[0]);
    // The swept agent has no MAC and no switch port: a box with its address and no port.
    const agent = byName.get('host-10-20-40-2')!;
    const agentChassis = edgesOut(next, agent.id, 'HasChassis')[0]!.to;
    expect(edgesOut(next, agentChassis, 'HasPort')).toEqual([]);
    // Once added, neither is found again; one undo takes both away.
    expect(finds(next, f).map((x) => x.name)).not.toContain('web-01');
    expect(undo(next, next.batches.at(-1)!.id, OPTS).nodes.filter((n) => n.absentSince === undefined).length).toBe(doc.nodes.filter((n) => n.absentSince === undefined).length);
  });

  it('adds nothing when nothing is ticked', () => {
    const { doc, sw } = design();
    expect(addFinds(doc, found(sw.deviceId), new Set(), { x: 0, y: 0 }, OPTS)).toBe(doc);
  });
});
