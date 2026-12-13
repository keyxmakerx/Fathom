// MOD-12 DNS commands. The guards are the REAL Rust ones (`bash scripts/build-wasm.sh` first); this file proves the
// commands build one undoable change each, that the engine accepts what they write, that what the Rust guards refuse
// (a second server of one software on a box, a forward to itself, a repeated forward or zone, a name or an address the
// scalars refuse) is refused in the Rust words with no rule copied here, and that the panel reads what was written.
import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { beforeAll, describe, expect, it } from 'vitest';

import { Engine } from '../engine/engine';
import { Mirror } from '../engine/mirror';
import { fileLoader } from '../engine/wasm';
import { applyChange, changeOf, readChange, writeChange } from './change';
import { createSketchDevice, removeChassis } from './commands';
import { addContainer, containersOnDevice, removeContainer } from './docker';
import {
  DnsRefusalError,
  addDnsServer,
  addForward,
  checkedDnsChange,
  dnsOfDevice,
  dnsServer,
  dnsServerChoices,
  dnsServersOf,
  dnsZoneChoices,
  removeDnsServer,
  removeForward,
  serveZone,
  setForwarders,
  splitAddresses,
  stopServing,
  updateDnsServer,
  type DnsChange,
} from './dns';
import { setDeviceField } from './edit';
import { edgesIn, edgesOut, emptyDocument, findNode, parseNodeId, type Document } from './model';
import { undo } from './undo';

const WASM_PATH = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../../public/engine/fathom_wasm.wasm');
if (!existsSync(WASM_PATH)) throw new Error(`${WASM_PATH} missing: run \`bash scripts/build-wasm.sh\` first.`);

const NOW = 1_700_000_000_000;
const ME = '01HF7YAT000000000000000007';
let tick = 0;
const at = () => ({ actor: ME, now: NOW + ++tick });

interface Fixture {
  doc: Document;
  /** The firewall (Painite), the Pi (Ruby) and the Docker host with a CoreDNS-ready container. */
  painite: string;
  ruby: string;
  host: string;
  coredns: string;
}

function fixture(): Fixture {
  let doc = createSketchDevice(emptyDocument(), at());
  doc = createSketchDevice(doc, at());
  doc = createSketchDevice(doc, at());
  const [painite, ruby, host] = doc.nodes.filter((n) => parseNodeId(n.id).kind === 'Device').map((n) => n.id);
  doc = setDeviceField(doc, painite, 'hostname', 'Painite', at());
  doc = setDeviceField(doc, ruby, 'hostname', 'Ruby', at());
  doc = setDeviceField(doc, host, 'hostname', 'BlackOpal', at());
  doc = addContainer(doc, { hostDeviceId: host, name: 'coredns' }, at());
  const coredns = containersOnDevice(doc, host).find((c) => c.name === 'coredns')!.id;
  return { doc, painite, ruby, host, coredns };
}

/** The owner's sketch: Unbound on Painite forwarding to Ruby's Pi-hole for everything, and `lab.internal` to CoreDNS. */
function sketch() {
  const f = fixture();
  let doc = addDnsServer(f.doc, { ownerId: f.painite, software: 'unbound', role: 'resolver', forwarders: ['1.1.1.1', '9.9.9.9'] }, at());
  doc = addDnsServer(doc, { ownerId: f.ruby, software: 'pihole', role: 'both' }, at());
  doc = addDnsServer(doc, { ownerId: f.coredns, software: 'coredns', role: 'authoritative' }, at());
  const [unbound] = dnsServersOf(doc, f.painite);
  const [pihole] = dnsServersOf(doc, f.ruby);
  const [core] = dnsServersOf(doc, f.coredns);
  doc = addForward(doc, { serverId: unbound.id, targetId: pihole.id }, at());
  doc = addForward(doc, { serverId: unbound.id, targetId: core.id, domain: 'lab.internal' }, at());
  return { ...f, doc, unbound: unbound.id, pihole: pihole.id, core: core.id };
}

let mirror: Mirror;
beforeAll(async () => {
  mirror = new Mirror(await Engine.init(fileLoader(WASM_PATH)));
});

const live = (doc: Document, id: string) => findNode(doc, id)?.absentSince === undefined;
const made = (r: { doc: Document } | { refused: string }): Document => {
  if (!('doc' in r)) throw new Error(r.refused);
  return r.doc;
};
const refusedWith = (engine: Mirror, doc: Document, change: DnsChange): string => {
  engine.sync(doc);
  const r = checkedDnsChange(engine, doc, change, at());
  if ('doc' in r) throw new Error('was not refused');
  return r.refused;
};

describe('addDnsServer', () => {
  it('is one batch: the server, its software and role, outside forwarders and note, and the edge from its owner', () => {
    const { doc, painite } = fixture();
    const before = doc.batches.length;
    const next = addDnsServer(doc, { ownerId: painite, software: 'unbound', role: 'resolver', forwarders: ['1.1.1.1', '9.9.9.9'], note: 'the LAN resolver' }, at());
    expect(next.batches.length).toBe(before + 1);
    const [server] = dnsServersOf(next, painite);
    expect(server).toMatchObject({ software: 'unbound', softwareWords: 'Unbound', role: 'resolver', forwarders: ['1.1.1.1', '9.9.9.9'], note: 'the LAN resolver', ownerName: 'Painite', onHost: null, label: 'Painite (Unbound)' });
    expect(edgesOut(next, painite, 'HasDnsServer').map((e) => e.to)).toEqual([server.id]);
    expect(next.batches.at(-1)!.label).toBe('add DNS server Unbound on Painite');
    expect(next.batches.at(-1)!.ops.map((o) => o.type)).toEqual(['add_node', 'set_field', 'set_field', 'set_field', 'set_field', 'add_edge']);
  });

  it('writes no empty forwarders or note, and trims, drops blanks and repeats', () => {
    const { doc, painite } = fixture();
    const next = addDnsServer(doc, { ownerId: painite, software: 'dnsmasq', role: 'resolver', forwarders: [' 1.1.1.1 ', '', '1.1.1.1', '9.9.9.9'], note: '   ' }, at());
    expect(dnsServersOf(next, painite)[0]).toMatchObject({ forwarders: ['1.1.1.1', '9.9.9.9'], note: '' });
    expect(next.batches.at(-1)!.ops).toHaveLength(5);
    const bare = addDnsServer(doc, { ownerId: painite, software: 'dnsmasq', role: 'resolver', forwarders: [] }, at());
    expect(bare.batches.at(-1)!.ops.map((o) => o.type)).toEqual(['add_node', 'set_field', 'set_field', 'add_edge']);
  });

  it('runs on a container too, and says whose host it is on', () => {
    const { doc, coredns } = fixture();
    const next = addDnsServer(doc, { ownerId: coredns, software: 'coredns', role: 'authoritative' }, at());
    expect(dnsServersOf(next, coredns)[0]).toMatchObject({ ownerName: 'coredns', onHost: 'BlackOpal', label: 'coredns on BlackOpal (CoreDNS)' });
  });

  it('refuses a thing that is not there, the wrong kind, and a word that is not a choice', () => {
    const { doc, painite } = fixture();
    expect(() => addDnsServer(doc, { ownerId: 'device:01HF7YAT00000000000000NONE', software: 'unbound', role: 'resolver' }, at())).toThrow(DnsRefusalError);
    // A Site cannot run a DNS server: make one by serving a zone, then try.
    const one = addDnsServer(doc, { ownerId: painite, software: 'unbound', role: 'resolver' }, at());
    const withSite = serveZone(one, { serverId: dnsServersOf(one, painite)[0].id, zone: { name: 'x.example' } }, at());
    const siteId = withSite.nodes.find((n) => parseNodeId(n.id).kind === 'Site')!.id;
    expect(() => addDnsServer(withSite, { ownerId: siteId, software: 'unbound', role: 'resolver' }, at())).toThrow(/is not something that runs a DNS server/);
    expect(() => addDnsServer(doc, { ownerId: painite, software: 'bind9', role: 'resolver' }, at())).toThrow(/is not one of the DNS servers/);
    expect(() => addDnsServer(doc, { ownerId: painite, software: 'bind', role: 'caching' }, at())).toThrow(/resolver, authoritative, or both/);
    expect(dnsServersOf(doc, painite)).toEqual([]);
  });

  it('cuts a batch label that carries user text to the engine\'s limit', () => {
    const { doc, painite } = fixture();
    const named = setDeviceField(doc, painite, 'hostname', 'x'.repeat(60), at());
    const next = addDnsServer(named, { ownerId: painite, software: 'unbound', role: 'resolver' }, at());
    expect(new TextEncoder().encode(next.batches.at(-1)!.label).length).toBeLessThanOrEqual(60);
    expect(next.batches.at(-1)!.label.startsWith('add DNS server Unbound on xxx')).toBe(true);
  });
});

describe('updateDnsServer and setForwarders', () => {
  it('changes only what differs, as one change, and writes nothing for what is the same', () => {
    const { doc, painite } = fixture();
    const one = addDnsServer(doc, { ownerId: painite, software: 'unbound', role: 'resolver', forwarders: ['1.1.1.1'] }, at());
    const id = dnsServersOf(one, painite)[0].id;
    const next = updateDnsServer(one, id, { role: 'both', note: 'also serves lab.internal', forwarders: ['1.1.1.1'], software: 'unbound' }, at());
    expect(next.batches.length).toBe(one.batches.length + 1);
    expect(next.batches.at(-1)!.ops.map((o) => o.type)).toEqual(['set_field', 'set_field']);
    expect(dnsServer(next, id)).toMatchObject({ role: 'both', note: 'also serves lab.internal', forwarders: ['1.1.1.1'] });
    expect(() => updateDnsServer(next, id, { role: 'both' }, at())).toThrow(/Nothing was changed/);
    const cleared = updateDnsServer(next, id, { note: null, forwarders: null }, at());
    expect(dnsServer(cleared, id)).toMatchObject({ note: '', forwarders: [] });
    expect(() => updateDnsServer(cleared, id, { note: '  ', forwarders: [] }, at())).toThrow(/Nothing was changed/);
  });

  it('sets the outside forwarders in order and replaces them', () => {
    const { doc, painite } = fixture();
    const one = addDnsServer(doc, { ownerId: painite, software: 'unbound', role: 'resolver' }, at());
    const id = dnsServersOf(one, painite)[0].id;
    const two = setForwarders(one, id, ['9.9.9.9', '1.1.1.1'], at());
    expect(dnsServer(two, id)!.forwarders).toEqual(['9.9.9.9', '1.1.1.1']);
    expect(dnsServer(setForwarders(two, id, ['1.1.1.1'], at()), id)!.forwarders).toEqual(['1.1.1.1']);
    expect(() => setForwarders(two, id, ['9.9.9.9', '1.1.1.1'], at())).toThrow(/Nothing was changed/);
  });

  it('splits what a person typed into addresses and nothing more', () => {
    expect(splitAddresses('1.1.1.1, 9.9.9.9;  2606:4700:4700::1111\n')).toEqual(['1.1.1.1', '9.9.9.9', '2606:4700:4700::1111']);
    expect(splitAddresses('  ')).toEqual([]);
    expect(splitAddresses('1.1.1.1:53')).toEqual(['1.1.1.1:53']);
  });
});

describe('forwards and zones', () => {
  it('"Unbound forwards to Ruby" is a Forwards edge, and for one domain it carries the domain', () => {
    const { doc, unbound, pihole, core } = sketch();
    const [forAll, forLab] = edgesOut(doc, unbound, 'Forwards');
    expect(forAll.to).toBe(pihole);
    expect(forAll.fields['Forwards.domain']).toBeUndefined();
    expect(forLab.to).toBe(core);
    expect(forLab.fields['Forwards.domain']?.value).toBe('lab.internal');
    const view = dnsServer(doc, unbound)!;
    expect(view.forwards.map((f) => [f.to.label, f.domain])).toEqual([
      ['Ruby (Pi-hole)', null],
      ['coredns on BlackOpal (CoreDNS)', 'lab.internal'],
    ]);
    expect(view.forwarders).toEqual(['1.1.1.1', '9.9.9.9']);
  });

  it('the target reads "answers forwards from" its sender, once per forward', () => {
    const { doc, unbound, pihole, core } = sketch();
    expect(dnsServer(doc, pihole)!.answers.map((a) => [a.from.ownerName, a.domain])).toEqual([['Painite', null]]);
    expect(dnsServer(doc, core)!.answers.map((a) => [a.from.ownerName, a.domain])).toEqual([['Painite', 'lab.internal']]);
    expect(dnsServer(doc, unbound)!.answers).toEqual([]);
  });

  it('writes the domain the way the scalar stores it, and a blank one is every name', () => {
    const { doc, unbound, pihole } = sketch();
    const next = addForward(doc, { serverId: pihole, targetId: unbound, domain: '  Home.ARPA ' }, at());
    expect(dnsServer(next, pihole)!.forwards[0].domain).toBe('home.arpa');
    const blank = addForward(doc, { serverId: pihole, targetId: unbound, domain: '   ' }, at());
    expect(dnsServer(blank, pihole)!.forwards[0].domain).toBeNull();
    expect(next.batches.at(-1)!.ops.map((o) => o.type)).toEqual(['add_edge', 'set_field']);
  });

  it('removes one forward and nothing else, as one change', () => {
    const { doc, unbound, pihole, core } = sketch();
    const lab = dnsServer(doc, unbound)!.forwards.find((f) => f.domain === 'lab.internal')!;
    const next = removeForward(doc, lab.edgeId, at());
    expect(dnsServer(next, unbound)!.forwards.map((f) => f.to.id)).toEqual([pihole]);
    expect(dnsServer(next, core)!.answers).toEqual([]);
    expect(next.batches.length).toBe(doc.batches.length + 1);
    expect(() => removeForward(next, lab.edgeId, at())).toThrow(DnsRefusalError);
    expect(() => removeForward(doc, 'serves:01HF7YAT00000000000000NONE', at())).toThrow(/not a live forward/);
  });

  it('serves a new zone on the Site of the server\'s box, a second server serves the same zone, and one stops', () => {
    const { doc, unbound, pihole } = sketch();
    const one = serveZone(doc, { serverId: unbound, zone: { name: ' Home.Arpa ' } }, at());
    expect(one.batches.length).toBe(doc.batches.length + 1);
    expect(one.nodes.filter((n) => parseNodeId(n.id).kind === 'Site')).toHaveLength(1);
    const [zone] = dnsZoneChoices(one);
    expect(zone).toMatchObject({ name: 'home.arpa' });
    expect(dnsServer(one, unbound)!.zones.map((z) => z.zone.name)).toEqual(['home.arpa']);
    const site = edgesIn(one, zone.id, 'HasDnsZone')[0].from;
    const two = serveZone(one, { serverId: pihole, zone: { zoneId: zone.id } }, at());
    expect(dnsZoneChoices(two)).toHaveLength(1);
    expect(edgesOut(two, site, 'HasDnsZone')).toHaveLength(1);
    expect(dnsServer(two, pihole)!.zones.map((z) => z.zone.name)).toEqual(['home.arpa']);
    const edge = dnsServer(two, unbound)!.zones[0].edgeId;
    const stopped = stopServing(two, edge, at());
    expect(dnsServer(stopped, unbound)!.zones).toEqual([]);
    expect(dnsServer(stopped, pihole)!.zones).toHaveLength(1);
    expect(dnsZoneChoices(stopped)).toHaveLength(1);
    expect(() => stopServing(stopped, edge, at())).toThrow(DnsRefusalError);
  });

  it('refuses a zone that is not there or is not a zone', () => {
    const { doc, unbound, painite } = sketch();
    expect(() => serveZone(doc, { serverId: unbound, zone: { zoneId: 'dns-zone:01HF7YAT00000000000000NONE' } }, at())).toThrow(DnsRefusalError);
    expect(() => serveZone(doc, { serverId: unbound, zone: { zoneId: painite } }, at())).toThrow(/is not a zone/);
    expect(() => serveZone(doc, { serverId: painite, zone: { name: 'a.example' } }, at())).toThrow(/not a live DNS server/);
  });

  it('offers every server in the design to forward to, the asking one too, and each zone once', () => {
    const { doc, unbound } = sketch();
    expect(dnsServerChoices(doc).map((s) => s.label)).toEqual(['coredns on BlackOpal (CoreDNS)', 'Painite (Unbound)', 'Ruby (Pi-hole)']);
    expect(dnsServerChoices(doc).some((s) => s.id === unbound)).toBe(true);
  });
});

describe('removing', () => {
  it('a server takes its forwards, in and out, and the zones it served stay', () => {
    const { doc, unbound, pihole, core } = sketch();
    const zoned = serveZone(doc, { serverId: pihole, zone: { name: 'home.arpa' } }, at());
    const next = removeDnsServer(zoned, pihole, at());
    expect(live(next, pihole)).toBe(false);
    expect(dnsServer(next, unbound)!.forwards.map((f) => f.to.id)).toEqual([core]);
    expect(dnsZoneChoices(next).map((z) => z.name)).toEqual(['home.arpa']);
    expect(next.batches.length).toBe(zoned.batches.length + 1);
    // One undo puts it all back.
    const back = undo(next, next.batches.at(-1)!.id, at());
    expect(dnsServer(back, unbound)!.forwards).toHaveLength(2);
    expect(dnsServer(back, pihole)!.zones).toHaveLength(1);
  });

  it('a container takes its DNS server with it, and the forwards that pointed at it', () => {
    const { doc, unbound, core, coredns } = sketch();
    const next = removeContainer(doc, coredns, at());
    expect(live(next, core)).toBe(false);
    expect(dnsServer(next, unbound)!.forwards.map((f) => f.domain)).toEqual([null]);
    expect(dnsServerChoices(next).map((s) => s.ownerName)).toEqual(['Painite', 'Ruby']);
  });

  it('a device takes its servers, and its containers\' servers, with it', () => {
    const { doc, unbound, core, host } = sketch();
    const chassis = edgesOut(doc, host, 'HasChassis')[0].to;
    const next = removeChassis(doc, chassis, at());
    expect(live(next, host)).toBe(false);
    expect(live(next, core)).toBe(false);
    expect(dnsServer(next, unbound)!.forwards.map((f) => f.domain)).toEqual([null]);
    expect(dnsServerChoices(next).map((s) => s.ownerName)).toEqual(['Painite', 'Ruby']);
  });

  it('a server whose box is gone is gone to every reader, even if its own node is still live', () => {
    const { doc, unbound, pihole, ruby } = sketch();
    const orphaned = { ...doc, nodes: doc.nodes.map((n) => (n.id === ruby ? { ...n, absentSince: NOW } : n)) };
    expect(dnsServer(orphaned, pihole)).toBeNull();
    expect(dnsServer(orphaned, unbound)!.forwards.map((f) => f.domain)).toEqual(['lab.internal']);
  });
});

describe('the panel reads', () => {
  it('a device and its containers, by the device or by its chassis', () => {
    const { doc, painite, host, core } = sketch();
    const dev = dnsOfDevice(doc, painite)!;
    expect(dev.deviceName).toBe('Painite');
    expect(dev.own.map((s) => s.software)).toEqual(['unbound']);
    expect(dev.containers).toEqual([]);
    const chassis = edgesOut(doc, host, 'HasChassis')[0].to;
    const viaChassis = dnsOfDevice(doc, chassis)!;
    expect(viaChassis.deviceId).toBe(host);
    expect(viaChassis.own).toEqual([]);
    expect(viaChassis.containers.map((c) => [c.name, c.servers.map((s) => s.id)])).toEqual([['coredns', [core]]]);
    expect(dnsOfDevice(doc, 'container:01HF7YAT00000000000000NONE')).toBeNull();
  });

  it('a container with no server is still listed, so a server can be added under it', () => {
    const { doc, host } = fixture();
    expect(dnsOfDevice(doc, host)!.containers.map((c) => [c.name, c.servers.length])).toEqual([['coredns', 0]]);
  });
});

describe('checkedDnsChange, with the Rust guards', () => {
  it('refuses a second server of one software on a box, in the guards own words, and changes nothing', () => {
    const { doc, painite } = sketch();
    const words = refusedWith(mirror, doc, { kind: 'add-server', fields: { ownerId: painite, software: 'unbound', role: 'both' } });
    expect(words).toContain('This device already runs Unbound');
    expect(dnsServersOf(doc, painite)).toHaveLength(1);
    // Another software on the same box, and the same software on a container, are fine.
    mirror.sync(doc);
    expect('doc' in checkedDnsChange(mirror, doc, { kind: 'add-server', fields: { ownerId: painite, software: 'dnsmasq', role: 'resolver' } }, at())).toBe(true);
  });

  it('says "container" for a container, and refuses a software change onto a twin', () => {
    const { doc, coredns, painite } = sketch();
    expect(refusedWith(mirror, doc, { kind: 'add-server', fields: { ownerId: coredns, software: 'coredns', role: 'both' } })).toContain('This container already runs CoreDNS');
    const two = made(
      (mirror.sync(doc), checkedDnsChange(mirror, doc, { kind: 'add-server', fields: { ownerId: painite, software: 'dnsmasq', role: 'resolver' } }, at())),
    );
    const dnsmasq = dnsServersOf(two, painite).find((s) => s.software === 'dnsmasq')!;
    expect(refusedWith(mirror, two, { kind: 'edit-server', id: dnsmasq.id, patch: { software: 'unbound' } })).toContain('already runs Unbound');
    mirror.sync(two);
    expect('doc' in checkedDnsChange(mirror, two, { kind: 'edit-server', id: dnsmasq.id, patch: { software: 'coredns' } }, at())).toBe(true);
  });

  it('refuses a server that forwards to itself, and the same forward twice, in the guards words', () => {
    const { doc, unbound, pihole } = sketch();
    expect(refusedWith(mirror, doc, { kind: 'add-forward', fields: { serverId: unbound, targetId: unbound } })).toContain('cannot forward to itself');
    expect(refusedWith(mirror, doc, { kind: 'add-forward', fields: { serverId: unbound, targetId: pihole } })).toContain('already forwards everything to that server');
    expect(refusedWith(mirror, doc, { kind: 'add-forward', fields: { serverId: unbound, targetId: dnsServerChoices(doc).find((s) => s.software === 'coredns')!.id, domain: 'LAB.internal' } })).toContain('already forwards "lab.internal"');
    mirror.sync(doc);
    const other = checkedDnsChange(mirror, doc, { kind: 'add-forward', fields: { serverId: pihole, targetId: unbound, domain: 'corp.example' } }, at());
    expect('doc' in other).toBe(true);
  });

  it('refuses a domain, a zone name and a forwarder the scalars refuse, in plain words, by asking Rust', () => {
    const { doc, unbound, pihole, painite } = sketch();
    const forward = (domain: string) => refusedWith(mirror, doc, { kind: 'add-forward', fields: { serverId: pihole, targetId: unbound, domain } });
    expect(forward('café.example')).toMatch(/cannot be used as a domain.*letters a to z/);
    expect(forward('lab..internal')).toMatch(/no empty part/);
    expect(forward('-lab.internal')).toMatch(/start or end with a hyphen/);
    expect(forward('lab.internal.')).toMatch(/no dot at the end/);
    const zone = (name: string) => refusedWith(mirror, doc, { kind: 'serve-zone', serverId: unbound, zone: { name } });
    expect(zone('Café.arpa')).toMatch(/cannot be used as a zone name.*letters a to z/);
    expect(zone('a..b')).toMatch(/no empty part/);
    expect(zone(`${'a'.repeat(64)}.example`)).toMatch(/at most 63/);
    const forwarders = (list: string[]) => refusedWith(mirror, doc, { kind: 'edit-server', id: unbound, patch: { forwarders: list } });
    expect(forwarders(['1.1.1.1:53'])).toMatch(/must be an IPv4 or IPv6 address/);
    expect(forwarders(['dns.google'])).toMatch(/must be an IPv4 or IPv6 address/);
    expect(forwarders(['10.0.0.0/8'])).toMatch(/must be an IPv4 or IPv6 address/);
    expect(forwarders(['2606:4700:4700:0:0:0:0:1111'])).toContain('"2606:4700:4700::1111"');
    expect(forwarders(['01.1.1.1'])).toMatch(/IPv4 or IPv6 address|leading zeros/);
    mirror.sync(doc);
    for (const ok of [['1.1.1.1'], ['2606:4700:4700::1111', '9.9.9.9'], []]) {
      expect('doc' in checkedDnsChange(mirror, doc, { kind: 'edit-server', id: unbound, patch: { forwarders: ok } }, at())).toBe(true);
    }
    expect(painite).toBeTruthy();
  });

  it('refuses a zone the Site already holds, whatever its capitals, and serving one twice', () => {
    const { doc, unbound, pihole } = sketch();
    const one = made((mirror.sync(doc), checkedDnsChange(mirror, doc, { kind: 'serve-zone', serverId: unbound, zone: { name: 'home.arpa' } }, at())));
    expect(refusedWith(mirror, one, { kind: 'serve-zone', serverId: pihole, zone: { name: 'HOME.arpa' } })).toContain('already has a zone "home.arpa"');
    const [zone] = dnsZoneChoices(one);
    expect(refusedWith(mirror, one, { kind: 'serve-zone', serverId: unbound, zone: { zoneId: zone.id } })).toContain('already serves that zone');
    mirror.sync(one);
    expect('doc' in checkedDnsChange(mirror, one, { kind: 'serve-zone', serverId: pihole, zone: { zoneId: zone.id } }, at())).toBe(true);
  });

  it('holds no copy of the rules: no name or address pattern and no limits are in the module', () => {
    const source = readFileSync(path.resolve(path.dirname(fileURLToPath(import.meta.url)), 'dns.ts'), 'utf8');
    expect(source).not.toMatch(/\b(63|253)\b/);
    expect(source).not.toMatch(/a-z0-9/);
    expect(source).not.toMatch(/isIpAddr|isCanonicalIpv4|ipAddr\(|IPV6/);
    expect(source).not.toMatch(/forwards-itself|already runs/);
  });

  it('the engine takes what the commands write, and the server reads the same change the browser sends', () => {
    const { doc, painite, unbound, pihole } = sketch();
    mirror.sync(doc);
    const change: DnsChange = { kind: 'add-server', fields: { ownerId: painite, software: 'dnsmasq', role: 'resolver', forwarders: ['9.9.9.9'] } };
    const ok = made(checkedDnsChange(mirror, doc, change, at()));
    const wire = readChange(writeChange(changeOf(doc, ok)));
    const replayed = applyChange(doc, wire);
    expect(dnsServersOf(replayed, painite).map((s) => s.software)).toEqual(['dnsmasq', 'unbound']);
    expect(unbound && pihole).toBeTruthy();
  });

  it('is one batch and one undo step for each command', () => {
    const { doc, painite, unbound, pihole } = sketch();
    mirror.sync(doc);
    const steps: DnsChange[] = [
      { kind: 'add-server', fields: { ownerId: painite, software: 'dnsmasq', role: 'resolver' } },
      { kind: 'edit-server', id: unbound, patch: { role: 'both', forwarders: ['8.8.8.8'] } },
      { kind: 'add-forward', fields: { serverId: pihole, targetId: unbound, domain: 'corp.example' } },
      { kind: 'serve-zone', serverId: pihole, zone: { name: 'corp.example' } },
      { kind: 'remove-server', id: pihole },
    ];
    for (const step of steps) {
      const next = made(checkedDnsChange(mirror, doc, step, at()));
      expect(next.batches.length).toBe(doc.batches.length + 1);
      const back = undo(next, next.batches.at(-1)!.id, at());
      expect(dnsServersOf(back, painite).map((s) => s.software)).toEqual(['unbound']);
      expect(dnsServer(back, unbound)!.forwards).toHaveLength(2);
      expect(dnsServer(back, unbound)!.forwarders).toEqual(['1.1.1.1', '9.9.9.9']);
    }
  });
});
