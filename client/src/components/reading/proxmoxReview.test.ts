import { describe, expect, it } from 'vitest';

import { createSketchDevice } from '../../document/commands';
import { setDeviceField } from '../../document/edit';
import { bridgesOf, guestsOf } from '../../document/guests';
import { emptyDocument, parseNodeId, type Document } from '../../document/model';
import { readPlain, writePlain } from '../../document/plain';
import { undo } from '../../document/undo';
import { acceptProxmox, readProxmox, reviewProxmox, type ProxmoxReading } from './proxmoxReview';

const OPTS = { now: 1_700_000_000_000, actor: 'test' };

function device(doc: Document, hostname: string): { doc: Document; id: string } {
  const had = new Set(doc.nodes.map((n) => n.id));
  const d = createSketchDevice(doc, { ...OPTS, hostname });
  return { doc: d, id: d.nodes.find((n) => !had.has(n.id) && parseNodeId(n.id).kind === 'Device')!.id };
}

// The shape helpers/reader/src/proxmox.rs writes, for a two-node cluster "lab".
function reading(over: Partial<{ guests: unknown[]; nodes: unknown[] }> = {}): ProxmoxReading {
  const raw = {
    version: '9.0.3',
    cluster: { name: 'lab' },
    nodes: over.nodes ?? [
      {
        name: 'pve-01',
        online: true,
        local: true,
        interfaces: [
          { name: 'enp1s0f0', type: 'eth', ports: [], members: [], bondMode: null, vlanAware: false, addresses: [], active: true },
          { name: 'enp1s0f1', type: 'eth', ports: [], members: [], bondMode: null, vlanAware: false, addresses: [], active: true },
          { name: 'bond0', type: 'bond', ports: [], members: ['enp1s0f0', 'enp1s0f1'], bondMode: '802.3ad', vlanAware: false, addresses: [], active: true },
          { name: 'vmbr0', type: 'bridge', ports: ['bond0'], members: [], bondMode: null, vlanAware: true, addresses: ['10.0.10.5/24'], active: true },
        ],
      },
      { name: 'pve-02', online: true, local: false, interfaces: [] },
    ],
    guests: over.guests ?? [
      { vmid: 104, node: 'pve-01', type: 'qemu', status: 'running', template: false, name: 'gitea', tags: [], nics: [{ name: 'net0', model: 'virtio', mac: 'BC:24:11:AA:BB:3A', bridge: 'vmbr0', tag: 10, addresses: ['10.0.10.31/24'] }] },
      { vmid: 201, node: 'pve-01', type: 'lxc', status: 'running', template: false, name: 'pihole', tags: [], nics: [{ name: 'net0', guestName: 'eth0', mac: 'BC:24:11:CC:DD:01', bridge: 'vmbr0', tag: 30, addresses: ['10.0.30.53/24', 'fd00::53/64'] }] },
    ],
  };
  return readProxmox(raw)!;
}

function keysOf(rows: ReturnType<typeof reviewProxmox>): Set<string> {
  return new Set(rows.filter((r) => r.ticked).map((r) => r.key));
}

describe('a Proxmox reading against the design (ADR-0095 §4)', () => {
  it('refuses what the reader does not write, and keeps guests whose settings were not read', () => {
    expect(readProxmox(null)).toBeNull();
    expect(readProxmox({ nodes: 'x', guests: [] })).toBeNull();
    const r = readProxmox({ nodes: [], guests: [{ vmid: 7, node: 'a', type: 'qemu', status: 'weird', template: false }, { vmid: -1, node: 'a', type: 'qemu' }, { vmid: 8, node: 'a', type: 'docker' }] })!;
    expect(r.guests).toHaveLength(1);
    expect(r.guests[0]).toMatchObject({ vmid: 7, status: 'other', nics: null });
  });

  it('suggests a new node, its bridges and guests, ticked; and writes them as one undo step', () => {
    const pve1 = device(emptyDocument(), 'pve-01');
    const rows = reviewProxmox(pve1.doc, pve1.id, reading());
    expect(rows.map((r) => [r.key, r.state, r.ticked])).toEqual([
      ['node:pve-02', 'new', true],
      ['bridge:pve-01:vmbr0', 'new', true],
      ['guest:104', 'new', true],
      ['guest:201', 'new', true],
    ]);
    expect(rows[2]).toMatchObject({ thing: 'gitea', sub: 'VM 104 · on pve-01', says: 'running · net0 vmbr0 tag 10 · 10.0.10.31' });
    expect(rows[1]!.says).toBe('bridge on bond0 (enp1s0f0, enp1s0f1), VLAN-aware');

    const next = acceptProxmox(pve1.doc, pve1.id, reading(), keysOf(rows), OPTS);
    expect(next.batches.length).toBe(pve1.doc.batches.length + 1);
    const guests = guestsOf(next, pve1.id);
    expect(guests.map((g) => [g.vmid, g.name, g.type, g.state])).toEqual([
      [104, 'gitea', 'vm', 'running'],
      [201, 'pihole', 'container', 'running'],
    ]);
    // The IPv6 address has no place in the schema yet and is left out; the MAC is canonical.
    expect(guests[1]!.nics[0]).toMatchObject({ name: 'net0', mac: 'bc:24:11:cc:dd:01', tag: 30, addresses: ['10.0.30.53/24'], onName: 'vmbr0' });
    const [vmbr0] = bridgesOf(next, pve1.id);
    expect(vmbr0).toMatchObject({ name: 'vmbr0', vlanAware: true });
    expect(vmbr0!.ports).toMatchObject([{ name: 'bond0', bond: { mode: 'lacp', members: [{ name: 'enp1s0f0' }, { name: 'enp1s0f1' }] } }]);
    expect(next.nodes.some((n) => parseNodeId(n.id).kind === 'Device' && n.fields['Device.hostname']?.value === 'pve-02')).toBe(true);

    // What it wrote is in the schema: the design saves and opens again byte for byte.
    const bytes = writePlain(next);
    expect(writePlain(readPlain(bytes))).toEqual(bytes);
    // One undo takes all of it away.
    const undone = undo(next, next.batches.at(-1)!.id, OPTS);
    expect(guestsOf(undone, pve1.id)).toEqual([]);
    expect(bridgesOf(undone, pve1.id)).toEqual([]);

    // Read again: everything matches, nothing is ticked.
    const again = reviewProxmox(next, pve1.id, reading());
    expect(again.map((r) => [r.key, r.state, r.ticked])).toEqual([
      // The box made for pve-02 is a server, so its row is ticked: it writes nothing itself.
      ['node:pve-02', 'match', true],
      ['bridge:pve-01:vmbr0', 'match', false],
      ['guest:104', 'match', false],
      ['guest:201', 'match', false],
    ]);
  });

  it('marks a guest that moved nodes as Moved, and one Proxmox no longer lists as Gone, never ticked', () => {
    const pve1 = device(emptyDocument(), 'pve-01');
    const pve2 = device(pve1.doc, 'pve-02');
    pve2.doc = setDeviceField(pve2.doc, pve2.id, 'role', 'server', OPTS);
    let doc = acceptProxmox(pve2.doc, pve1.id, reading(), keysOf(reviewProxmox(pve2.doc, pve1.id, reading())), OPTS);
    const gitea = guestsOf(doc, pve1.id).find((g) => g.vmid === 104)!;

    const later = reading({
      guests: [{ vmid: 104, node: 'pve-02', type: 'qemu', status: 'running', template: false, name: 'gitea', tags: [], nics: [{ name: 'net0', mac: 'BC:24:11:AA:BB:3A', bridge: 'vmbr0', tag: 10, addresses: ['10.0.10.31/24'] }] }],
    });
    const rows = reviewProxmox(doc, pve1.id, later);
    expect(rows.find((r) => r.key === 'guest:104')).toMatchObject({ state: 'moved', ticked: true, says: 'now on pve-02', design: 'on pve-01' });
    const gone = rows.find((r) => r.state === 'gone')!;
    expect(gone).toMatchObject({ thing: 'pihole', ticked: false, says: 'not listed any more' });

    // Accepting what is ticked moves gitea, keeping its id, and leaves pihole.
    doc = acceptProxmox(doc, pve1.id, later, keysOf(rows), OPTS);
    expect(guestsOf(doc, pve2.id).map((g) => g.id)).toEqual([gitea.id]);
    expect(guestsOf(doc, pve1.id).map((g) => g.name)).toEqual(['pihole']);
    // pve-02 has no vmbr0 in the design, so gitea's NIC plugs into nothing there rather than across nodes.
    expect(guestsOf(doc, pve2.id)[0]!.nics[0]!.on).toBeNull();

    // Ticking Gone by hand takes pihole and its NIC away.
    const rows2 = reviewProxmox(doc, pve1.id, later);
    const goneKey = rows2.find((r) => r.state === 'gone')!.key;
    doc = acceptProxmox(doc, pve1.id, later, new Set([goneKey]), OPTS);
    expect(guestsOf(doc, pve1.id)).toEqual([]);
    expect(doc.nodes.filter((n) => parseNodeId(n.id).kind === 'GuestNic' && n.absentSince === undefined)).toHaveLength(1);
  });

  it('finds a guest by its MAC when its number changed, and says nothing is gone from a cut-short list', () => {
    const pve1 = device(emptyDocument(), 'pve-01');
    const doc = acceptProxmox(pve1.doc, pve1.id, reading(), keysOf(reviewProxmox(pve1.doc, pve1.id, reading())), OPTS);
    const renumbered = reading({
      guests: [{ vmid: 304, node: 'pve-01', type: 'qemu', status: 'stopped', template: false, name: 'gitea', tags: [], nics: [{ name: 'net0', mac: 'BC:24:11:AA:BB:3A', bridge: 'vmbr0', tag: 10, addresses: ['10.0.10.31/24'] }] }],
    });
    const rows = reviewProxmox(doc, pve1.id, renumbered);
    expect(rows.find((r) => r.key === 'guest:304')).toMatchObject({ state: 'differ', design: 'running, number 104', ticked: true });
    expect(rows.filter((r) => r.state === 'gone').map((r) => r.thing)).toEqual(['pihole']);
    expect(reviewProxmox(doc, pve1.id, renumbered, ['guests']).filter((r) => r.state === 'gone')).toEqual([]);
  });

  it('skips a guest on a new node whose row is not ticked', () => {
    const pve1 = device(emptyDocument(), 'pve-01');
    const r = reading({ guests: [{ vmid: 500, node: 'pve-02', type: 'lxc', status: 'running', template: false, name: 'dns', tags: [], nics: [] }] });
    const rows = reviewProxmox(pve1.doc, pve1.id, r);
    expect(rows.find((x) => x.key === 'guest:500')).toMatchObject({ state: 'new', needs: ['node:pve-02'] });
    const keys = keysOf(rows);
    keys.delete('node:pve-02');
    const next = acceptProxmox(pve1.doc, pve1.id, r, keys, OPTS);
    expect(next.nodes.some((n) => parseNodeId(n.id).kind === 'Guest')).toBe(false);
  });

  it('changes nothing on another device the reading names until its node row is ticked, and never ticks one that is not a server', () => {
    // Attack round, card d57: a host that lists an unrelated hypervisor and a switch as its nodes.
    const pve1 = device(emptyDocument(), 'pve-01');
    const hv = device(pve1.doc, 'hv-b');
    let doc = setDeviceField(hv.doc, hv.id, 'role', 'server', OPTS);
    const sw = device(doc, 'core-sw1');
    doc = setDeviceField(sw.doc, sw.id, 'role', 'switch', OPTS);
    const own = reading({ nodes: [{ name: 'hv-b', online: true, local: true, interfaces: [] }], guests: [{ vmid: 300, node: 'hv-b', type: 'qemu', status: 'running', name: 'payroll', nics: [{ name: 'net0', mac: 'BC:24:11:00:00:01', addresses: [] }] }] });
    doc = acceptProxmox(doc, hv.id, own, keysOf(reviewProxmox(doc, hv.id, own)), OPTS);
    const hostile = reading({
      nodes: [
        { name: 'pve-01', online: true, local: true, interfaces: [] },
        { name: 'hv-b', online: true, local: false, interfaces: [] },
        { name: 'core-sw1', online: true, local: false, interfaces: [{ name: 'vmbr0', type: 'bridge', ports: [], members: [], bondMode: null, vlanAware: false, addresses: [] }] },
      ],
      guests: [
        { vmid: 555, node: 'pve-01', type: 'qemu', status: 'running', name: 'renamed', nics: [{ name: 'net0', mac: 'BC:24:11:00:00:01', addresses: [] }] },
        { vmid: 900, node: 'core-sw1', type: 'qemu', status: 'running', name: 'x', nics: [] },
      ],
    });
    const rows = reviewProxmox(doc, pve1.id, hostile);
    expect(rows.find((r) => r.key === 'node:hv-b')).toMatchObject({ gate: true, ticked: true, design: 'a server named hv-b' });
    expect(rows.find((r) => r.key === 'node:core-sw1')).toMatchObject({ gate: true, ticked: false, design: 'a switch named core-sw1' });
    const moved = rows.find((r) => r.key === 'guest:555')!;
    expect(moved).toMatchObject({ state: 'moved', design: 'payroll on hv-b', needs: ['node:hv-b'] });
    expect(rows.find((r) => r.key === 'guest:900')!.needs).toEqual(['node:core-sw1']);

    // With the default ticks the switch is untouched; unticking hv-b leaves payroll where it is.
    const keys = keysOf(rows);
    let next = acceptProxmox(doc, pve1.id, hostile, keys, OPTS);
    expect(guestsOf(next, sw.id)).toEqual([]);
    expect(bridgesOf(next, sw.id)).toEqual([]);
    keys.delete('node:hv-b');
    next = acceptProxmox(doc, pve1.id, hostile, keys, OPTS);
    expect(guestsOf(next, hv.id).map((g) => g.name)).toEqual(['payroll']);
    expect(guestsOf(next, pve1.id)).toEqual([]);
  });

  it('keeps the first of two guests with one number, and of two nodes with one name', () => {
    const r = readProxmox({ nodes: [{ name: 'a' }, { name: 'a' }], guests: [{ vmid: 1, node: 'a', type: 'qemu', name: 'one' }, { vmid: 1, node: 'a', type: 'lxc', name: 'two' }] })!;
    expect(r.nodes).toHaveLength(1);
    expect(r.guests.map((g) => g.name)).toEqual(['one']);
  });
});
