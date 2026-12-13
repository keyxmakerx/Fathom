import { describe, expect, it } from 'vitest';

import { addSketchPort, createSketchDevice } from '../../document/commands';
import { addEdge, begin, finish } from '../../document/freeform';
import { bridgesOf } from '../../document/guests';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import type { PortView } from '../../document/view';
import { acceptProxmox, readProxmox, reviewProxmox } from '../reading/proxmoxReview';
import { hasHypervisorInside, hypervisorLayout, type Box } from './hypervisor';

const OPTS = { now: 1_700_000_000_000, actor: 'test' };

function host(): { doc: Document; deviceId: string; ports: PortView[] } {
  let doc = createSketchDevice(emptyDocument(), { ...OPTS, hostname: 'pve-01' });
  const deviceId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Device')!.id;
  const chassisId = doc.nodes.find((n) => parseNodeId(n.id).kind === 'Chassis')!.id;
  const ports: PortView[] = [];
  for (const label of ['1', '2']) {
    const before = new Set(doc.nodes.map((n) => n.id));
    doc = addSketchPort(doc, chassisId, { label, connector: 'rj45', face: 'front' }, OPTS);
    const id = doc.nodes.find((n) => !before.has(n.id) && parseNodeId(n.id).kind === 'PhysicalPort')!.id;
    ports.push({ id, label } as PortView);
  }
  const reading = readProxmox({
    nodes: [
      {
        name: 'pve-01',
        online: true,
        local: true,
        interfaces: [
          { name: 'bond0', type: 'bond', ports: [], members: ['enp1s0f0', 'enp1s0f1'], bondMode: '802.3ad', vlanAware: false, addresses: [] },
          { name: 'vmbr0', type: 'bridge', ports: ['bond0'], members: [], bondMode: null, vlanAware: true, addresses: [] },
          { name: 'vmbr1', type: 'bridge', ports: [], members: [], bondMode: null, vlanAware: false, addresses: [] },
        ],
      },
    ],
    guests: [
      { vmid: 104, node: 'pve-01', type: 'qemu', status: 'running', template: false, name: 'gitea', nics: [{ name: 'net0', mac: 'BC:24:11:AA:BB:3A', bridge: 'vmbr0', tag: 10, addresses: ['10.0.10.31/24'] }, { name: 'net1', bridge: 'vmbr1', addresses: [] }] },
      { vmid: 201, node: 'pve-01', type: 'lxc', status: 'running', template: false, name: 'pihole', nics: [{ name: 'net0', bridge: 'vmbr0', tag: 30, addresses: ['10.0.30.53/24'] }] },
      { vmid: 120, node: 'pve-01', type: 'qemu', status: 'stopped', template: false, name: 'win-test', nics: [{ name: 'net0', bridge: 'vmbr0', tag: 20, addresses: [] }] },
      { vmid: 130, node: 'pve-01', type: 'qemu', status: 'running', template: false, name: 'lonely', nics: [{ name: 'net0', bridge: 'vmbr9', addresses: [] }] },
    ],
  })!;
  const keys = new Set(reviewProxmox(doc, deviceId, reading).filter((r) => r.ticked).map((r) => r.key));
  doc = acceptProxmox(doc, deviceId, reading, keys, OPTS);
  // Tie the bond's members to jacks 1 and 2, as the Ports tab's tie does.
  const members = bridgesOf(doc, deviceId)[0]!.ports[0]!.bond!.members;
  const b = begin(doc, OPTS);
  members.forEach((m, i) => addEdge(b, 'Occupies', m.id, ports[i]!.id));
  return { doc: finish(b, 'tie'), deviceId, ports };
}

const onEdge = (p: { x: number; y: number }, box: Box) =>
  ((p.x === box.x || p.x === box.x + box.w) && p.y >= box.y && p.y <= box.y + box.h) || ((p.y === box.y || p.y === box.y + box.h) && p.x >= box.x && p.x <= box.x + box.w);

describe('the Inside stop of a hypervisor (ADR-0103, mockup d57-3)', () => {
  it('draws the bond, the bridges and every guest, a stopped one quiet', () => {
    const { doc, deviceId, ports } = host();
    expect(hasHypervisorInside(doc, deviceId)).toBe(true);
    expect(hasHypervisorInside(emptyDocument(), deviceId)).toBe(false);
    const l = hypervisorLayout(doc, deviceId, ports);
    expect(l.ports.map((p) => [p.name, p.words])).toEqual([['bond0', 'LACP · ports 1, 2']]);
    expect(l.bridges.map((b) => [b.name, b.vlanAware, b.plugged])).toEqual([
      ['vmbr0', true, 3],
      ['vmbr1', false, 1],
    ]);
    expect(l.guests.map((g) => [g.name, g.sub, g.quiet])).toEqual([
      ['gitea', 'VM 104 · running', false],
      ['win-test', 'VM 120 · stopped', true],
      ['pihole', 'CT 201 · running', false],
      ['lonely', 'VM 130 · running', false],
    ]);
    expect(l.guests[0]!.nics.map((n) => n.text)).toEqual(['net0 · tag 10 · 10.0.10.31', 'net1 · untagged']);
    // A NIC on a bridge the design does not have plugs into nothing, and no line is drawn for it.
    expect(l.guests[3]!.nics[0]).toMatchObject({ text: 'net0 · on nothing', jack: null });
  });

  it('starts and ends every line on the two boxes it joins, and no two boxes overlap', () => {
    const { doc, deviceId, ports } = host();
    const l = hypervisorLayout(doc, deviceId, ports);
    const boxes = new Map<string, Box>();
    for (const j of l.jacks) boxes.set(j.id, j);
    for (const p of l.ports) boxes.set(p.id, p);
    for (const b of l.bridges) boxes.set(b.id, b);
    for (const g of l.guests) for (const n of g.nics) if (n.jack) boxes.set(n.id, n.jack);
    // Jack to bond (2), bond to bridge (1), bridge to NIC (4: gitea's two, pihole, win-test).
    expect(l.lines).toHaveLength(7);
    for (const line of l.lines) {
      const [a, b] = line.id.split('>');
      expect(onEdge(line.from, boxes.get(a!)!), `${line.id} starts on ${a}`).toBe(true);
      expect(onEdge(line.to, boxes.get(b!)!), `${line.id} ends on ${b}`).toBe(true);
      expect(line.d.startsWith(`M ${line.from.x} ${line.from.y} `)).toBe(true);
      expect(line.d.endsWith(`, ${line.to.x} ${line.to.y}`)).toBe(true);
    }
    const all: Box[] = [...l.ports, ...l.bridges, ...l.guests];
    for (let i = 0; i < all.length; i += 1)
      for (let k = i + 1; k < all.length; k += 1) {
        const p = all[i]!;
        const q = all[k]!;
        const apart = p.x + p.w <= q.x || q.x + q.w <= p.x || p.y + p.h <= q.y || q.y + q.h <= p.y;
        expect(apart).toBe(true);
      }
    for (const box of all) expect(box.y + box.h).toBeLessThanOrEqual(l.height);
  });
});
